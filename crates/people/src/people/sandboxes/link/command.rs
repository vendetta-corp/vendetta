//! A command to a sandbox whose link may be cut under it. The host makes its
//! own request ID for each (`vendetta_protocol::RETRIED`), under which the
//! sandbox's worker runs it at most once; so when a link ends before the
//! answer, the command is asked again over the next one, as often as its
//! time allows, and neither lost nor done twice.

use super::{Lease, Link, conn::Unwritten};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{RETRIED, STILL_RUNNING, SandboxState};
use vendetta_protocol_rt::{Uncertain, deadline, uncertain, with_request_id};

/// How often a command whose link was cut looks for the next one.
const LOOK: Duration = Duration::from_millis(100);
/// How long a command that no link carried yet waits for the next: past that
/// it is refused, certainly not done, before its caller stops listening.
const UNSENT: Duration = Duration::from_secs(10);

impl Link {
    /// [`Self::call`], and for a retried command the same again over the next
    /// link when this one is cut: `timeout` bounds it all. An outcome still
    /// unknown then is uncertain, as is any error to a second ask: that may be
    /// refused for what the first one did.
    pub(crate) fn command(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.command_about(method, params, timeout, |_| Ok(None))
    }

    /// [`Self::command`] about the agent whose handle `find` gives: handles
    /// are a connection's own, so each ask finds it again. An agent a second
    /// ask no longer finds, perhaps as the first one ended it, keeps its last
    /// handle: the worker answers the request ID before it looks at that.
    pub(crate) fn command_about(
        &self,
        method: &str,
        mut params: Value,
        timeout: Duration,
        mut find: impl FnMut(&mut Lease) -> Result<Option<String>>,
    ) -> Result<Value> {
        if !RETRIED.contains(&method) {
            let mut lease = self.lease()?;
            if let Some(id) = find(&mut lease)? {
                params["id"] = json!(id);
            }
            return lease.call(method, params, timeout);
        }
        let params = with_request_id(params)?;
        let end = Instant::now() + deadline::within(timeout);
        deadline::by(end, || {
            self.repeated(self.lease()?, method, params, (UNSENT, end), find)
        })
    }

    /// Asks the sandbox's worker `method`, which knows a repeat by its
    /// `params`, until it answers or `timeout` passes, over as many links as
    /// that takes, a link that is down now included.
    pub(super) fn persist(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let end = Instant::now() + timeout;
        deadline::by(end, || {
            let lease = self
                .next(end)
                .with_context(|| format!("sandbox_unreachable: no link carried {method}"))?;
            self.repeated(lease, method, params, (timeout, end), |_| Ok(None))
        })
    }

    /// Asks on `lease`, and again on each next link while the last one was
    /// cut: until `end`, or while nothing carried it yet, for `unsent`.
    fn repeated(
        &self,
        mut lease: Lease,
        method: &str,
        mut params: Value,
        (unsent, end): (Duration, Instant),
        mut find: impl FnMut(&mut Lease) -> Result<Option<String>>,
    ) -> Result<Value> {
        // Why its outcome is unknown, once a link carried it.
        let mut lost: Option<anyhow::Error> = None;
        loop {
            let asked = match find(&mut lease) {
                Err(error) if lease.closed() || (lost.is_some() && !lease.healthy()) => {
                    Err(Unwritten(format!("{error:#}")).into())
                }
                Err(error) if lost.is_none() => return Err(error),
                found => {
                    if let Ok(Some(id)) = found {
                        params["id"] = json!(id);
                    }
                    lease.call(
                        method,
                        params.clone(),
                        end.saturating_duration_since(Instant::now()),
                    )
                }
            };
            drop(lease);
            let error = match asked {
                Ok(answer) => return Ok(answer),
                Err(error) => error,
            };
            let running = lost.is_some() && error.to_string().ends_with(STILL_RUNNING);
            let mut refused = None;
            if uncertain(&error) || running {
                lost.get_or_insert(error);
            } else if error.is::<Unwritten>() {
                refused = Some(error);
            } else if let Some(first) = lost {
                return Err(Uncertain(format!(
                    "{first:#}; asked again under its request ID: {error:#}"
                ))
                .into());
            } else {
                return Err(error);
            }
            let until = if lost.is_some() {
                end
            } else {
                end.min(Instant::now() + unsent)
            };
            lease = match self.next(until) {
                Some(next) => next,
                None => return Err(lost.or(refused).expect("it failed for one of these")),
            };
        }
    }

    /// A connection on the next link that answers, by `until`: none sooner
    /// when the sandbox stopped or is made again, as its worker is gone.
    fn next(&self, until: Instant) -> Option<Lease> {
        loop {
            if matches!(
                self.known().state,
                None | Some(SandboxState::Stopped | SandboxState::Updating)
            ) {
                return None;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            if let Ok(lease) = self.lease() {
                return Some(lease);
            }
            thread::sleep(LOOK.min(left));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::scripted::{Linked, Next, linked, running, wait};
    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    fn send(linked: &Linked, timeout: Duration) -> Result<Value> {
        linked
            .link
            .command("send_message", json!({"id": "a1", "text": "hi"}), timeout)
    }

    #[test]
    fn a_command_whose_link_is_cut_runs_once_and_is_answered_however_often_that_happens() {
        let linked = linked(&[("send_message", Ok(json!({"sent": true})))]);
        running(&linked);
        let _relinking = linked.relinking();
        let cuts = [Next::CutUnread, Next::CutRun];
        for round in 0..48_usize {
            // None to three cuts, before or after it ran, in every order.
            let next: Vec<Next> = (0..round % 4)
                .map(|cut| cuts[(round >> (2 + cut)) & 1].clone())
                .collect();
            linked.sandbox.next("send_message", &next);
            assert_eq!(send(&linked, LONG).unwrap(), json!({"sent": true}));
            assert_eq!(linked.sandbox.ran.lock().unwrap().len(), round + 1);
        }
        let asked = linked.sandbox.asked("send_message");
        assert_eq!(asked.len(), 48 + 12 * (1 + 2 + 3));
        let mut ids: Vec<&str> = asked
            .iter()
            .map(|params| params["request_id"].as_str().unwrap())
            .collect();
        ids.dedup();
        assert_eq!(
            ids.len(),
            48,
            "a new ID each time, the same when asked again"
        );
    }

    #[test]
    fn a_command_still_running_when_asked_again_is_waited_for() {
        let linked = linked(&[("send_message", Ok(json!({"sent": true})))]);
        running(&linked);
        let _relinking = linked.relinking();
        let running = Next::Answer(Err(format!("send_message {STILL_RUNNING}")));
        linked
            .sandbox
            .next("send_message", &[Next::CutRun, running.clone(), running]);
        assert_eq!(send(&linked, LONG).unwrap(), json!({"sent": true}));
        assert_eq!(linked.sandbox.asked("send_message").len(), 4);
        assert_eq!(linked.sandbox.ran.lock().unwrap().len(), 1);
    }

    /// Any other error to a second ask may be what the first one led to.
    #[test]
    fn an_error_when_asked_again_leaves_the_outcome_uncertain_and_the_first_one_is_certain() {
        let linked = linked(&[]);
        running(&linked);
        let _relinking = linked.relinking();
        let refused = Next::Answer(Err("not_found: agent closed".into()));
        linked
            .sandbox
            .next("send_message", &[Next::CutRun, refused.clone()]);
        let error = send(&linked, LONG).unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        assert!(format!("{error:#}").contains("agent closed"), "{error:#}");
        linked.sandbox.next("send_message", &[refused]);
        let error = send(&linked, LONG).unwrap_err();
        assert!(!uncertain(&error), "{error:#}");
    }

    /// A close that ran ended the agent, so no handle is found for it: the
    /// worker knows the request ID all the same.
    #[test]
    fn an_agent_no_longer_found_is_asked_about_under_its_last_handle() {
        let linked = linked(&[("close_agent", Ok(json!({"closed": true})))]);
        running(&linked);
        let _relinking = linked.relinking();
        linked.sandbox.next("close_agent", &[Next::CutRun]);
        let mut found = 0;
        let answer = linked
            .link
            .command_about("close_agent", json!({"id": "outer"}), LONG, |_| {
                found += 1;
                Ok((found == 1).then(|| "a7".into()))
            })
            .unwrap();
        assert_eq!((answer, found), (json!({"closed": true}), 2));
        let asked = linked.sandbox.asked("close_agent");
        assert_eq!(asked.len(), 2);
        assert!(asked.iter().all(|params| params["id"] == "a7"), "{asked:?}");
    }

    #[test]
    fn a_link_that_is_down_refuses_a_command_at_once_and_it_is_not_sent_later() {
        let linked = linked(&[]);
        running(&linked);
        linked.sandbox.cut();
        wait("the link to end", || {
            linked.link.known().state == Some(SandboxState::Unreachable)
        });
        let started = Instant::now();
        let error = send(&linked, LONG).unwrap_err();
        assert!(!uncertain(&error), "{error:#}");
        assert!(started.elapsed() < Duration::from_secs(5));
        let _relinking = linked.relinking();
        running(&linked);
        assert!(linked.sandbox.asked("send_message").is_empty());
    }

    /// A request its link never took goes out on the next one, or was
    /// certainly not done.
    #[test]
    fn a_command_no_link_took_goes_over_the_next_or_is_refused() {
        let linked = linked(&[]);
        running(&linked);
        let ask = |unsent: Duration, end: Duration| {
            let lease = linked.link.lease().unwrap();
            linked.sandbox.cut();
            wait("the link to end", || lease.closed());
            let params = with_request_id(json!({"id": "a1"})).unwrap();
            let until = (unsent, Instant::now() + end);
            linked
                .link
                .repeated(lease, "send_message", params, until, |_| Ok(None))
        };
        let error = ask(Duration::from_millis(300), LONG).unwrap_err();
        assert!(!uncertain(&error), "{error:#}");
        assert!(linked.sandbox.asked("send_message").is_empty());
        let _relinking = linked.relinking();
        running(&linked);
        ask(LONG, LONG).unwrap();
        assert_eq!(linked.sandbox.asked("send_message").len(), 1);
    }

    #[test]
    fn a_command_waits_for_the_next_link_no_longer_than_its_time_or_its_callers() {
        let linked = linked(&[]);
        running(&linked);
        let started = Instant::now();
        linked.sandbox.next("send_message", &[Next::CutRun]);
        let error = send(&linked, Duration::from_millis(500)).unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        let relinking = linked.relinking();
        running(&linked);
        drop(relinking);
        // A loop with a heartbeat runs its calls under a deadline of its own.
        linked.sandbox.next("send_message", &[Next::CutRun]);
        let error = deadline::by(Instant::now() + Duration::from_millis(500), || {
            send(&linked, Duration::from_secs(170))
        })
        .unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn a_command_cut_by_its_sandbox_stopping_is_uncertain_without_a_wait() {
        let linked = linked(&[]);
        running(&linked);
        linked.sandbox.next("send_message", &[Next::CutRun]);
        thread::scope(|scope| {
            let sent = scope.spawn(|| send(&linked, LONG));
            wait("the cut", || {
                linked.link.known().state == Some(SandboxState::Unreachable)
            });
            linked.state(SandboxState::Stopped);
            let error = sent.join().unwrap().unwrap_err();
            assert!(uncertain(&error), "{error:#}");
        });
    }

    /// A sandbox's worker knows only the listed ones by a request ID
    /// (`service_call` is none: `docs/dev/people.md`).
    #[test]
    fn any_other_call_is_never_asked_again() {
        let linked = linked(&[]);
        running(&linked);
        let _relinking = linked.relinking();
        linked.sandbox.next("service_call", &[Next::CutUnread]);
        let error = linked
            .link
            .command("service_call", json!({}), LONG)
            .unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        running(&linked);
        let asked = linked.sandbox.asked("service_call");
        assert_eq!(asked.len(), 1);
        assert!(asked[0].get("request_id").is_none());
    }
}
