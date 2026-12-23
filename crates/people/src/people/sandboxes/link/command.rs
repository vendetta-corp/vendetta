//! A command to a sandbox whose link may be cut under it. A message or a launch
//! ([`WAITS`]) then waits for the next link: done twice it does harm, and lost
//! nobody may see it. The host makes its own request ID for each, under which
//! the sandbox's worker runs it at most once, so it is asked again, as often as
//! its time allows. What is said to one agent stays in its order. Any other
//! command ends with its link, as every call does.

use super::{Lease, Link, Links, conn::Conn, conn::Unwritten};
use crate::people::sandboxes::route;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol_rt::{STILL_RUNNING, Uncertain, deadline, uncertain, with_request_id};

/// Messages and launches: each a retried command
/// (`vendetta_protocol_rt::RETRIED`).
pub(crate) const WAITS: &[&str] = &[
    "send_message",
    "send_image",
    "deliver_first",
    "create_agent",
];

/// How often a command whose link was cut looks for the next one.
fn look() -> Duration {
    vendetta_protocol::timer("LINK_LOOK", Duration::from_millis(100))
}
/// How long a command waits for links, and for its turn on them, all its waits
/// together: a host that is gone for longer answers nobody who still listens.
const LINKLESS: Duration = Duration::from_secs(60);
/// The same for the chooser, whose open box holds the keys until its answer.
const CHOOSER_LINKLESS: Duration = Duration::from_secs(15);

thread_local! {
    static BY_CHOOSER: Cell<bool> = const { Cell::new(false) };
}

/// Says whether the chooser asks for what this thread does next.
pub fn by_chooser(chooser: bool) {
    BY_CHOOSER.set(chooser);
}

fn linkless() -> Duration {
    if BY_CHOOSER.get() {
        vendetta_protocol::deadline("CHOOSER_LINKLESS", CHOOSER_LINKLESS)
    } else {
        vendetta_protocol::deadline("LINKLESS", LINKLESS)
    }
}

/// What one command waits for, and how long.
struct Waits<'a> {
    /// When it ends, whatever it waits for.
    end: Instant,
    /// How long it may yet wait for a link.
    linkless: Duration,
    /// Its turn, when it is about an agent.
    turn: Option<Turn<'a>>,
}

impl Waits<'_> {
    fn left(&self) -> Duration {
        self.end.saturating_duration_since(Instant::now())
    }
}

/// A command being asked about an agent, over the link that first carried it.
pub(super) struct Asked {
    /// The agent's sandbox and key.
    agent: (String, String),
    conn: Arc<Conn>,
}

/// A command's place among those about its agent, in the order they were first
/// asked, until it is answered or given up.
struct Turn<'a>(&'a Links, Arc<Asked>);

impl<'a> Turn<'a> {
    fn take(links: &'a Links, link: &Link, agent: &str, lease: &Lease) -> Self {
        // One agent, by its process or by its conversation.
        let agents = link.agents_and_teams().0;
        let named = agents.iter().find(|one| one["conversation_key"] == agent);
        let key = named.and_then(|named| named["process_key"].as_str());
        let asked = Arc::new(Asked {
            agent: (link.sandbox.name.clone(), key.unwrap_or(agent).to_owned()),
            conn: lease.conn.clone(),
        });
        links.asked.lock().unwrap().push(asked.clone());
        Self(links, asked)
    }

    /// Whether none before it lost its link and is still to be answered.
    fn has_come(&self) -> bool {
        let asked = self.0.asked.lock().unwrap();
        asked
            .iter()
            .take_while(|other| !Arc::ptr_eq(other, &self.1))
            .all(|other| other.agent != self.1.agent || !other.conn.closed.load(Ordering::Acquire))
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut asked = self.0.asked.lock().unwrap();
        asked.retain(|other| !Arc::ptr_eq(other, &self.1));
    }
}

impl Links {
    /// A call of `sandbox`'s worker, about no agent.
    pub(crate) fn command(
        &self,
        sandbox: &str,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.command_about(sandbox, None, method, params, timeout, |_| Ok(None))
    }

    /// A call of `sandbox`'s worker about `agent`, a key of the sandbox's own.
    /// One of [`WAITS`] whose link is cut is asked again over the next one:
    /// `timeout` bounds it all, and [`linkless`] what it waits for links. Its
    /// outcome still unknown then is uncertain, as is any error to a second
    /// ask, which may be refused for what the first one did. `find` gives the
    /// agent's handle on a connection, the only one it is good on.
    pub(crate) fn command_about(
        &self,
        sandbox: &str,
        agent: Option<&str>,
        method: &str,
        mut params: Value,
        timeout: Duration,
        mut find: impl FnMut(&mut Lease) -> Result<Option<String>>,
    ) -> Result<Value> {
        let link = route::link(self, sandbox)?;
        let mut lease = link.lease()?;
        if !WAITS.contains(&method) {
            if let Some(id) = find(&mut lease)? {
                params["id"] = json!(id);
            }
            return lease.call(method, params, timeout);
        }
        let mut params = with_request_id(params)?;
        let mut waits = Waits {
            end: Instant::now() + deadline::within(timeout),
            linkless: linkless(),
            turn: agent.map(|agent| Turn::take(self, &link, agent, &lease)),
        };
        deadline::by(waits.end, || {
            if waits.turn.as_ref().is_some_and(|turn| !turn.has_come()) {
                let Some(next) = self.next(sandbox, &mut waits) else {
                    // Stopped, gone or without a link, it says so itself.
                    route::link(self, sandbox)?.answering()?;
                    bail!(
                        "sandbox_busy: what this agent was told before still waits for its \
                         sandbox; try again"
                    );
                };
                lease = next;
            }
            match ask(&mut lease, method, &mut params, &waits, &mut find, false) {
                Err(error) if uncertain(&error) => {
                    drop(lease);
                    self.again(sandbox, error, method, params, waits, find)
                }
                answer => answer,
            }
        })
    }

    /// Asks `sandbox`'s worker `method`, which knows a repeat by its
    /// `params`, until it answers or `timeout` passes, over as many links as
    /// that takes, a link that is down now included.
    pub(super) fn persist(
        &self,
        sandbox: &str,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let waits = Waits {
            end: Instant::now() + timeout,
            linkless: timeout,
            turn: None,
        };
        let first = Uncertain(format!("{method} was not answered")).into();
        deadline::by(waits.end, || {
            self.again(sandbox, first, method, params, waits, |_| Ok(None))
        })
    }

    /// Asks again on each next link for as long as `waits` allows: `first` is
    /// why the first ask's outcome is unknown.
    fn again(
        &self,
        sandbox: &str,
        first: anyhow::Error,
        method: &str,
        mut params: Value,
        mut waits: Waits,
        mut find: impl FnMut(&mut Lease) -> Result<Option<String>>,
    ) -> Result<Value> {
        while let Some(mut lease) = self.next(sandbox, &mut waits) {
            match ask(&mut lease, method, &mut params, &waits, &mut find, true) {
                Err(error)
                    if uncertain(&error)
                        || error.is::<Unwritten>()
                        || error.to_string().ends_with(STILL_RUNNING) => {}
                Err(error) => {
                    return Err(Uncertain(format!(
                        "{first:#}; asked again under its request ID: {error:#}"
                    ))
                    .into());
                }
                answer => return answer,
            }
            // A link that is up and yet did not carry it is not asked in a spin.
            thread::sleep(look().min(waits.left()));
        }
        Err(first)
    }

    /// A connection on `sandbox`'s next link that answers, once the command's
    /// turn has come: none when `waits` are over, or sooner when the sandbox
    /// was removed, stopped, or is made again, as its worker is gone. Looked
    /// up each time, as settings that change make its `Link` anew.
    fn next(&self, sandbox: &str, waits: &mut Waits) -> Option<Lease> {
        let began = Instant::now();
        let until = waits.end.min(began + waits.linkless);
        loop {
            let link = self.get(sandbox)?;
            let left = until.saturating_duration_since(Instant::now());
            if link.ended() || left.is_zero() {
                return None;
            }
            if waits.turn.as_ref().is_none_or(Turn::has_come)
                && let Ok(lease) = deadline::by(until, || link.lease())
            {
                waits.linkless = waits.linkless.saturating_sub(began.elapsed());
                return Some(lease);
            }
            thread::sleep(look().min(left));
        }
    }
}

/// Asks once, about the agent `find` names on `lease`. One that a repeat,
/// `again`, no longer finds, perhaps as the first ask ended it, keeps its last
/// handle: the worker answers the request ID before it looks at that.
fn ask(
    lease: &mut Lease,
    method: &str,
    params: &mut Value,
    waits: &Waits,
    find: &mut impl FnMut(&mut Lease) -> Result<Option<String>>,
    again: bool,
) -> Result<Value> {
    match find(lease) {
        Ok(None) => {}
        Ok(Some(id)) => params["id"] = json!(id),
        Err(_) if lease.failed() => {
            let unsent = "sandbox_unreachable: the sandbox did not answer; nothing was sent";
            return Err(Unwritten(unsent.into()).into());
        }
        Err(error) if !again => return Err(error),
        Err(_) => {}
    }
    lease.call(method, params.clone(), waits.left())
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

    /// Its agent ended after it read the message, so no handle is found for it:
    /// the worker knows the request ID all the same.
    #[test]
    fn an_agent_no_longer_found_is_asked_about_under_its_last_handle() {
        let linked = linked(&[("send_message", Ok(json!({"sent": true})))]);
        running(&linked);
        let _relinking = linked.relinking();
        linked.sandbox.next("send_message", &[Next::CutRun]);
        let mut found = 0;
        let message = json!({"id": "outer"});
        let answer = linked
            .links
            .command_about("m", Some("p1"), "send_message", message, LONG, |_| {
                found += 1;
                anyhow::ensure!(found == 1, "not_found: agent closed");
                Ok(Some("a7".into()))
            })
            .unwrap();
        assert_eq!((answer, found), (json!({"sent": true}), 2));
        let asked = linked.sandbox.asked("send_message");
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

    /// As when the link is down already.
    #[test]
    fn a_command_its_link_never_took_is_refused_at_once() {
        let linked = linked(&[]);
        running(&linked);
        let _relinking = linked.relinking();
        let cut = |lease: &mut Lease| {
            linked.sandbox.cut();
            wait("the link to end", || lease.failed());
        };
        for (looks, refusal) in [
            (true, "sandbox_unreachable: the sandbox's link ended"),
            (false, "sandbox_unreachable: the sandbox did not answer"),
        ] {
            running(&linked);
            let mut finds = 0;
            let params = json!({"id": "outer"});
            let error = linked
                .links
                .command_about("m", Some("p1"), "send_message", params, LONG, |lease| {
                    finds += 1;
                    cut(lease);
                    anyhow::ensure!(looks, "the listing was cut off");
                    Ok(None)
                })
                .unwrap_err();
            assert!(!uncertain(&error), "{error:#}");
            assert!(format!("{error:#}").starts_with(refusal), "{error:#}");
            assert_eq!(finds, 1);
        }
        running(&linked);
        assert!(linked.sandbox.asked("send_message").is_empty());
    }

    /// Two commands about one agent on a link that reads neither, then the
    /// next link: the second is asked again only once the first is answered.
    #[test]
    fn what_is_said_to_one_agent_is_asked_again_in_its_order() {
        // SAFETY: nextest runs each test in a process of its own; nothing else reads the environment here.
        unsafe { std::env::set_var("VENDETTA_TEST_LINK_LOOK_MS", "5") };
        let process = vendetta_protocol::process_key("boot", "claude", 7, "9");
        let conversation = vendetta_protocol::conversation_key("boot", "claude", 7, "9", "c1");
        let agent = json!({"process_key": process, "conversation_key": conversation});
        let linked = linked(&[("list_agents", Ok(json!({"agents": [agent]})))]);
        let _relinking = linked.relinking();
        for (first, then) in [
            (("send_message", &process), ("send_image", &process)),
            (("send_image", &process), ("send_message", &process)),
            // A new agent's first message names its conversation.
            (("deliver_first", &conversation), ("send_message", &process)),
        ] {
            running(&linked);
            let about = |(method, agent): (&'static str, &String)| {
                let params = json!({"id": "a1"});
                let links = &linked.links;
                links.command_about("m", Some(agent), method, params, LONG, |_| Ok(None))
            };
            // Still running at the first repeats, so that the other one's
            // would be answered before it.
            let still = Next::Answer(Err(format!("{} {STILL_RUNNING}", first.0)));
            linked
                .sandbox
                .next(first.0, &[Next::Unanswered, still.clone(), still]);
            linked.sandbox.next(then.0, &[Next::Unanswered]);
            let asked = |(method, _): (&str, &String)| linked.sandbox.asked(method);
            let before = (asked(first).len(), asked(then).len());
            thread::scope(|scope| {
                let one = scope.spawn(|| about(first));
                wait("the first ask", || asked(first).len() > before.0);
                let two = scope.spawn(|| about(then));
                wait("the second ask", || asked(then).len() > before.1);
                linked.sandbox.cut();
                one.join().unwrap().unwrap();
                two.join().unwrap().unwrap();
            });
            let ran = linked.sandbox.ran.lock().unwrap();
            let ran: Vec<&str> = ran.iter().rev().take(2).map(|ran| ran.0.as_str()).collect();
            let id = |which| asked(which).last().unwrap()["request_id"].clone();
            assert_eq!(
                [id(then), id(first)],
                [ran[0], ran[1]],
                "{first:?} {then:?}"
            );
        }
        assert!(linked.links.asked.lock().unwrap().is_empty());
    }

    /// What is said after a cut waits for what was said before it, answered or
    /// given up, and what is said to another agent does not.
    #[test]
    fn a_message_does_not_overtake_one_waiting_to_be_asked_again() {
        // SAFETY: nextest runs each test in a process of its own; nothing else reads the environment here.
        unsafe { std::env::set_var("VENDETTA_TEST_LINK_LOOK_MS", "5") };
        let linked = linked(&[]);
        running(&linked);
        let _relinking = linked.relinking();
        let still = Next::Answer(Err(format!("send_message {STILL_RUNNING}")));
        linked.sandbox.next("send_message", &[Next::CutUnread]);
        linked.sandbox.next("send_message", &vec![still; 1000]);
        let about = |agent, method, timeout| {
            let (links, params) = (&linked.links, json!({"id": "a1"}));
            links.command_about("m", Some(agent), method, params, timeout, |_| Ok(None))
        };
        thread::scope(|scope| {
            let early = scope.spawn(|| about("p1", "send_message", Duration::from_millis(600)));
            wait("its repeat", || {
                linked.sandbox.asked("send_message").len() > 1
            });
            about("p2", "send_image", LONG).unwrap();
            let busy = about("p1", "send_image", Duration::from_millis(20)).unwrap_err();
            assert!(!uncertain(&busy), "{busy:#}");
            assert!(format!("{busy:#}").starts_with("sandbox_busy"), "{busy:#}");
            about("p1", "deliver_first", LONG).unwrap();
            let early = early.join().unwrap().unwrap_err();
            assert!(uncertain(&early), "{early:#}");
        });
        assert_eq!(linked.sandbox.asked("send_image").len(), 1);
        let methods = linked.sandbox.methods();
        let last = |method| methods.iter().rposition(|asked| asked == method).unwrap();
        assert!(last("send_message") < last("deliver_first"));
    }

    /// Not "try again": there is nothing to try it on.
    #[test]
    fn a_message_waiting_its_turn_says_that_its_sandbox_stopped_or_is_gone() {
        // SAFETY: nextest runs each test in a process of its own; nothing else reads the environment here.
        unsafe { std::env::set_var("VENDETTA_TEST_LINK_LOOK_MS", "5") };
        type End = fn(&Linked);
        let ends: [(End, &str); 2] = [
            (
                |linked| linked.state(SandboxState::Stopped),
                "sandbox_stopped",
            ),
            (Linked::remove, "sandbox_unavailable"),
        ];
        for (end, refusal) in ends {
            let linked = linked(&[]);
            running(&linked);
            let relinking = linked.relinking();
            let still = Next::Answer(Err(format!("send_message {STILL_RUNNING}")));
            linked.sandbox.next("send_message", &[Next::CutUnread]);
            linked.sandbox.next("send_message", &vec![still; 1000]);
            let about = |method| {
                let (links, params) = (&linked.links, json!({"id": "a1"}));
                links.command_about("m", Some("p1"), method, params, LONG, |_| Ok(None))
            };
            thread::scope(|scope| {
                let early = scope.spawn(|| about("send_message"));
                wait("its repeat", || {
                    linked.sandbox.asked("send_message").len() > 1
                });
                let waiting = scope.spawn(|| about("send_image"));
                wait("the second to wait its turn", || {
                    linked.links.asked.lock().unwrap().len() == 2
                });
                drop(relinking);
                linked.sandbox.cut();
                wait("the link to end", || {
                    linked.link.known().state == Some(SandboxState::Unreachable)
                });
                end(&linked);
                assert!(uncertain(&early.join().unwrap().unwrap_err()));
                let error = waiting.join().unwrap().unwrap_err();
                assert!(!uncertain(&error), "{error:#}");
                assert!(format!("{error:#}").starts_with(refusal), "{error:#}");
            });
            assert!(linked.sandbox.asked("send_image").is_empty());
        }
    }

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
        assert!(!lease.failed(), "its link ended");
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

    /// Whoever asked sees at once that it failed, and what became of it: an
    /// open question still shows, a second resume is refused (`service_call`
    /// may do anything: `docs/dev/people.md`).
    #[test]
    fn any_other_command_ends_with_its_link_and_is_never_asked_again() {
        let linked = linked(&[]);
        for method in [
            "close_agent",
            "interrupt_agent",
            "restart_agent",
            "resume_agent",
            "answer_agent_question",
            "mute_agents",
            "service_call",
        ] {
            running(&linked);
            linked.sandbox.next(method, &[Next::CutUnread]);
            let started = Instant::now();
            let error = linked.command(method, json!({}), LONG).unwrap_err();
            assert!(uncertain(&error), "{error:#}");
            assert!(started.elapsed() < LONG / 2, "{:?}", started.elapsed());
            let _relinking = linked.relinking();
            running(&linked);
            let asked = linked.sandbox.asked(method);
            assert_eq!(asked.len(), 1);
            assert!(asked[0].get("request_id").is_none());
        }
    }

    #[test]
    fn whatever_waits_is_a_retried_command() {
        for method in WAITS {
            assert!(vendetta_protocol_rt::RETRIED.contains(method), "{method}");
        }
    }
}
