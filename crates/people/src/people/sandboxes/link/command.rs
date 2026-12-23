//! A command to a sandbox whose link may be cut under it. The host makes its
//! own request ID for each (`vendetta_protocol::RETRIED`), under which the
//! sandbox's worker runs it at most once; so when a link ends before the
//! answer, the command is asked again over the next one, as often as its
//! time allows, and neither lost nor done twice.

use super::{Lease, Links, conn::Unwritten};
use crate::people::sandboxes::route;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{RETRIED, STILL_RUNNING};
use vendetta_protocol_rt::{Uncertain, deadline, uncertain, with_request_id};

/// How often a command whose link was cut looks for the next one.
fn look() -> Duration {
    vendetta_protocol::timer("LINK_LOOK", Duration::from_millis(100))
}
/// How long a command that no link carried yet tries the next ones: past that
/// it is refused, certainly not done, before its caller stops listening.
const UNSENT: Duration = Duration::from_secs(10);
/// How long a command waits without a link, all its waits together: a host
/// that is gone for longer answers nobody who still listens.
const LINKLESS: Duration = Duration::from_secs(60);

/// How long one command may take.
struct Waits {
    /// When it ends, whatever it waits for.
    end: Instant,
    /// How long it tries to be carried at all.
    unsent: Duration,
    /// How long it may yet wait without a link.
    linkless: Duration,
}

impl Links {
    /// A call of `sandbox`'s worker, and for a retried command the same again
    /// over the next link when this one is cut: `timeout` bounds it all, and
    /// [`LINKLESS`] what it waits for links. An outcome still unknown then is
    /// uncertain, as is any error to a second ask: that may be refused for
    /// what the first one did.
    pub(crate) fn command(
        &self,
        sandbox: &str,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.command_about(sandbox, method, params, timeout, |_| Ok(None))
    }

    /// [`Self::command`] about the agent whose handle `find` gives: handles
    /// are a connection's own, so each ask finds it again. An agent a second
    /// ask no longer finds, perhaps as the first one ended it, keeps its last
    /// handle: the worker answers the request ID before it looks at that.
    pub(crate) fn command_about(
        &self,
        sandbox: &str,
        method: &str,
        mut params: Value,
        timeout: Duration,
        mut find: impl FnMut(&mut Lease) -> Result<Option<String>>,
    ) -> Result<Value> {
        let link = route::link(self, sandbox)?;
        if !RETRIED.contains(&method) {
            let mut lease = link.lease()?;
            if let Some(id) = find(&mut lease)? {
                params["id"] = json!(id);
            }
            return lease.call(method, params, timeout);
        }
        let params = with_request_id(params)?;
        let waits = Waits {
            end: Instant::now() + deadline::within(timeout),
            unsent: UNSENT,
            linkless: vendetta_protocol::deadline("LINKLESS", LINKLESS),
        };
        deadline::by(waits.end, || {
            self.repeated(sandbox, link.lease()?, method, params, waits, find)
        })
    }

    /// Asks `sandbox`'s worker `method`, which knows a repeat by its
    /// `params`, until it answers or `timeout` passes, over as many links as
    /// that takes, a link that is down now included. Nobody waits for it but
    /// the sandbox's own agent, so it takes no part in [`LINKLESS`].
    pub(super) fn persist(
        &self,
        sandbox: &str,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let waits = Waits {
            end: Instant::now() + timeout,
            unsent: timeout,
            linkless: timeout,
        };
        deadline::by(waits.end, || {
            let lease = self
                .next(sandbox, waits.end)
                .with_context(|| format!("sandbox_unreachable: no link carried {method}"))?;
            self.repeated(sandbox, lease, method, params, waits, |_| Ok(None))
        })
    }

    /// Asks on `lease`, and again on each next link while the last one was
    /// cut, for as long as `waits` allows.
    fn repeated(
        &self,
        sandbox: &str,
        mut lease: Lease,
        method: &str,
        mut params: Value,
        mut waits: Waits,
        mut find: impl FnMut(&mut Lease) -> Result<Option<String>>,
    ) -> Result<Value> {
        // Why its outcome is unknown, once a link carried it.
        let mut lost: Option<anyhow::Error> = None;
        // When it is given up while none did, from the first that failed to.
        let mut unsent: Option<Instant> = None;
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
                        waits.end.saturating_duration_since(Instant::now()),
                    )
                }
            };
            let cut = lease.closed();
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
            let failed = Instant::now();
            let until = if lost.is_some() {
                waits.end
            } else {
                waits
                    .end
                    .min(*unsent.get_or_insert_with(|| failed + waits.unsent))
            };
            // A link that is up and yet did not carry it is not asked in a spin.
            if !cut {
                thread::sleep(look().min(until.saturating_duration_since(failed)));
            }
            let looking = Instant::now();
            lease = match self.next(sandbox, until.min(looking + waits.linkless)) {
                Some(next) => next,
                None => return Err(lost.or(refused).expect("it failed for one of these")),
            };
            waits.linkless = waits.linkless.saturating_sub(looking.elapsed());
        }
    }

    /// A connection on `sandbox`'s next link that answers, by `until`: none
    /// sooner when the sandbox was removed, stopped, or is made again, as its
    /// worker is gone. Looked up each time, as settings that change make its
    /// `Link` anew.
    fn next(&self, sandbox: &str, until: Instant) -> Option<Lease> {
        loop {
            let link = self.get(sandbox)?;
            let left = until.saturating_duration_since(Instant::now());
            if link.ended() || left.is_zero() {
                return None;
            }
            if let Ok(lease) = deadline::by(until, || link.lease()) {
                return Some(lease);
            }
            thread::sleep(look().min(left));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::scripted::{Linked, Next, linked, running, wait};
    use super::*;
    use vendetta_protocol::SandboxState;

    const LONG: Duration = Duration::from_secs(30);

    fn send(linked: &Linked, timeout: Duration) -> Result<Value> {
        linked.command("send_message", json!({"id": "a1", "text": "hi"}), timeout)
    }

    #[test]
    fn a_command_whose_link_is_cut_runs_once_and_is_answered_however_often_that_happens() {
        // SAFETY: nextest runs each test in a process of its own; nothing else reads the environment here.
        unsafe { std::env::set_var("VENDETTA_TEST_LINK_LOOK_MS", "5") };
        let linked = linked(&[("send_message", Ok(json!({"sent": true})))]);
        running(&linked);
        let _relinking = linked.relinking();
        let kinds = [Next::CutUnread, Next::CutRun];
        // None to three cuts, before or after it ran, in every order.
        let rounds: Vec<Vec<Next>> = (0..=3_usize)
            .flat_map(|cuts| (0..1_usize << cuts).map(move |order| (cuts, order)))
            .map(|(cuts, order)| {
                (0..cuts)
                    .map(|cut| kinds[(order >> cut) & 1].clone())
                    .collect()
            })
            .collect();
        for (round, cuts) in rounds.iter().enumerate() {
            linked.sandbox.next("send_message", cuts);
            assert_eq!(send(&linked, LONG).unwrap(), json!({"sent": true}));
            assert_eq!(linked.sandbox.ran.lock().unwrap().len(), round + 1);
        }
        let asked = linked.sandbox.asked("send_message");
        let cuts: usize = rounds.iter().map(Vec::len).sum();
        assert_eq!((rounds.len(), asked.len()), (15, 15 + cuts));
        let mut ids: Vec<&str> = asked
            .iter()
            .map(|params| params["request_id"].as_str().unwrap())
            .collect();
        ids.dedup();
        assert_eq!(
            ids.len(),
            rounds.len(),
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
        let close = json!({"id": "outer"});
        let answer = linked
            .links
            .command_about("m", "close_agent", close, LONG, |_| {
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
        let ask = |unsent: Duration| {
            let lease = linked.link.lease().unwrap();
            linked.sandbox.cut();
            wait("the link to end", || lease.closed());
            unsent_for(&linked, lease, unsent, |_| Ok(None))
        };
        let error = ask(Duration::from_millis(300)).unwrap_err();
        assert!(!uncertain(&error), "{error:#}");
        assert!(linked.sandbox.asked("send_message").is_empty());
        let _relinking = linked.relinking();
        running(&linked);
        ask(LONG).unwrap();
        assert_eq!(linked.sandbox.asked("send_message").len(), 1);
    }

    /// Asks on `lease`, for `unsent` while no link carries it.
    fn unsent_for(
        linked: &Linked,
        lease: Lease,
        unsent: Duration,
        find: impl FnMut(&mut Lease) -> Result<Option<String>>,
    ) -> Result<Value> {
        let params = with_request_id(json!({"id": "a1"})).unwrap();
        let waits = Waits {
            end: Instant::now() + LONG,
            unsent,
            linkless: LONG,
        };
        linked
            .links
            .repeated("m", lease, "send_message", params, waits, find)
    }

    /// However many links end before they carried it.
    #[test]
    fn a_command_no_link_takes_is_refused_once_from_the_first_that_did_not() {
        let linked = linked(&[]);
        running(&linked);
        let _relinking = linked.relinking();
        let started = Instant::now();
        let mut tries = 0;
        let lease = linked.link.lease().unwrap();
        let error = unsent_for(&linked, lease, Duration::from_secs(1), |lease| {
            tries += 1;
            linked.sandbox.cut();
            wait("the link to end", || lease.closed());
            Ok(None)
        })
        .unwrap_err();
        assert!(!uncertain(&error), "{error:#}");
        assert!(tries > 1, "{tries}");
        assert!(started.elapsed() < LONG / 2, "{:?}", started.elapsed());
        assert!(linked.sandbox.asked("send_message").is_empty());
    }

    /// One frame longer than a link's line ends the link, and then the next.
    #[test]
    fn a_command_too_large_for_a_link_is_refused_and_the_link_goes_on() {
        let linked = linked(&[]);
        running(&linked);
        let lease = linked.link.lease().unwrap();
        let text = "x".repeat(49 << 20);
        let error = linked
            .command("send_message", json!({"id": "a1", "text": text}), LONG)
            .unwrap_err();
        assert!(!uncertain(&error), "{error:#}");
        let error = format!("{error:#}");
        assert!(
            error.starts_with("sandbox_unsupported: send_message is 50 MiB"),
            "{error}"
        );
        assert!(error.contains("at most 48 MiB"), "{error}");
        assert!(!lease.closed(), "its link ended");
        assert!(linked.sandbox.asked("send_message").is_empty());
        send(&linked, LONG).unwrap();
    }

    #[test]
    fn a_command_with_no_time_left_is_refused_and_not_sent() {
        let linked = linked(&[]);
        running(&linked);
        let error = deadline::by(Instant::now(), || send(&linked, LONG)).unwrap_err();
        assert!(!uncertain(&error), "{error:#}");
        send(&linked, LONG).unwrap();
        assert_eq!(linked.sandbox.asked("send_message").len(), 1);
    }

    /// Settings that change make a sandbox's `Link` anew.
    #[test]
    fn a_command_cut_as_its_sandboxs_settings_changed_goes_over_the_new_link() {
        let linked = linked(&[("send_message", Ok(json!({"sent": true})))]);
        running(&linked);
        linked.sandbox.next("send_message", &[Next::CutRun]);
        let started = Instant::now();
        thread::scope(|scope| {
            let sent = scope.spawn(|| send(&linked, LONG));
            wait("the cut", || {
                linked.link.known().state == Some(SandboxState::Unreachable)
            });
            linked.settle_anew();
            assert_eq!(sent.join().unwrap().unwrap(), json!({"sent": true}));
        });
        assert!(started.elapsed() < LONG / 2, "{:?}", started.elapsed());
        assert_eq!(linked.sandbox.ran.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_command_cut_by_its_sandbox_being_removed_is_uncertain_without_a_wait() {
        let linked = linked(&[]);
        running(&linked);
        linked.sandbox.next("send_message", &[Next::CutRun]);
        let started = Instant::now();
        thread::scope(|scope| {
            let sent = scope.spawn(|| send(&linked, LONG));
            wait("the cut", || {
                linked.link.known().state == Some(SandboxState::Unreachable)
            });
            linked.remove();
            let error = sent.join().unwrap().unwrap_err();
            assert!(uncertain(&error), "{error:#}");
        });
        assert!(started.elapsed() < LONG / 2, "{:?}", started.elapsed());
    }

    /// All its waits together, however often a link came back for a moment.
    #[test]
    fn a_command_waits_without_a_link_only_so_long_in_all() {
        // SAFETY: nextest runs each test in a process of its own; nothing else reads the environment here.
        unsafe { std::env::set_var("VENDETTA_TEST_LINKLESS_MS", "1500") };
        let linked = linked(&[]);
        running(&linked);
        let _relinking = linked.relinking_after(Duration::from_millis(300));
        linked
            .sandbox
            .next("send_message", &[const { Next::CutRun }; 60]);
        let error = send(&linked, LONG).unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        let asked = linked.sandbox.asked("send_message").len();
        assert!((2..10).contains(&asked), "{asked} asks");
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
        let error = linked.command("service_call", json!({}), LONG).unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        running(&linked);
        let asked = linked.sandbox.asked("service_call");
        assert_eq!(asked.len(), 1);
        assert!(asked[0].get("request_id").is_none());
    }
}
