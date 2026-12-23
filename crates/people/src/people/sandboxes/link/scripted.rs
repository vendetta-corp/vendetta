//! The host's link against a scripted sandbox in this process: a socket pair
//! for the reporter's pipe, the far end answering as a sandbox's worker would.

use super::*;
use crate::people::sandboxes::route::groups;
use std::{io::Write, os::unix::net::UnixStream};
use vendetta_agents::agents::{
    bindings::{self, Declared, Spec},
    group_members::{self, State},
};
use vendetta_protocol::{
    rpc::{
        activity::{ActivityEntry, ActivityKind},
        groups::{GroupTurnStart, Member, Place, Resume, TurnStarted, Why},
    },
    sandbox_key,
};

type Answer = std::result::Result<Value, String>;

/// An answer that waits for [`Sandboxed::release`].
const HELD: &str = "held";

/// The far end of a link: says hello, answers each request from `answers`
/// (else `{}`; an unknown method `hold` never), each op ok, and keeps what
/// it was asked.
struct Sandboxed {
    up: Mutex<UnixStream>,
    asked: Mutex<Vec<(String, Value)>>,
    answers: Mutex<HashMap<String, Answer>>,
    /// The connection and id of each request answered [`HELD`], by method.
    held: Mutex<Vec<(String, u32, u64)>>,
}

impl Sandboxed {
    fn line(&self, line: &Up) {
        let mut bytes = line.to_vec().unwrap();
        bytes.push(b'\n');
        let _ = self.up.lock().unwrap().write_all(&bytes);
    }

    fn frame(&self, c: u32, frame: &Frame) {
        let frame = serde_json::value::to_raw_value(frame).unwrap();
        self.line(&Up::Frame { c, frame });
    }

    fn event(&self, event: Event) {
        self.frame(EVENTS, &Frame::Event { seq: 1, event });
    }

    fn answer(&self, method: &str, answer: Answer) {
        self.answers.lock().unwrap().insert(method.into(), answer);
    }

    /// Answers `method`'s held requests, and those to come, with `result`.
    fn release(&self, method: &str, result: Value) {
        self.release_as(method, Ok(result));
    }

    fn release_as(&self, method: &str, answer: Answer) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(method.into(), answer.clone());
        let (held, other) = std::mem::take(&mut *self.held.lock().unwrap())
            .into_iter()
            .partition(|(held, ..)| held == method);
        *self.held.lock().unwrap() = other;
        for (_, c, id) in held {
            let (result, error) = match answer.clone() {
                Ok(result) => (Some(result), None),
                Err(error) => (None, Some(error)),
            };
            self.frame(c, &Frame::Response { id, result, error });
        }
    }

    fn asked(&self, method: &str) -> Vec<Value> {
        let asked = self.asked.lock().unwrap();
        asked
            .iter()
            .filter(|(asked, _)| asked == method)
            .map(|(_, params)| params.clone())
            .collect()
    }

    fn serve(&self, far: UnixStream) {
        let mut reader = BufReader::new(far);
        while let Ok(Some(line)) = read_line(&mut reader) {
            match Down::parse(&line) {
                Ok(Down::Frame { c, frame }) => {
                    let Ok(Frame::Request { id, method, params }) =
                        serde_json::from_str::<Frame>(frame.get())
                    else {
                        continue;
                    };
                    let after = params["after"].as_u64().unwrap_or(0);
                    self.asked.lock().unwrap().push((method.clone(), params));
                    if method == "hold" {
                        continue;
                    }
                    let answers = self.answers.lock().unwrap();
                    let answer = answers.get(&method).cloned();
                    if answer == Some(Err(HELD.into())) {
                        self.held.lock().unwrap().push((method, c, id));
                        continue;
                    }
                    drop(answers);
                    let (result, error) = match answer.unwrap_or_else(|| Ok(json!({}))) {
                        Ok(mut result) => {
                            // Paged as a worker's feed is.
                            if method == "activity"
                                && let Some(events) =
                                    result.get_mut("events").and_then(Value::as_array_mut)
                            {
                                events.retain(|entry| entry["seq"].as_u64() > Some(after));
                            }
                            (Some(result), None)
                        }
                        Err(error) => (None, Some(error)),
                    };
                    self.frame(c, &Frame::Response { id, result, error });
                }
                Ok(Down::Other(ToSandbox::Op { id, .. })) => {
                    self.line(&Up::Other(FromSandbox::Result {
                        id,
                        ok: Some(json!({})),
                        error: None,
                    }))
                }
                _ => {}
            }
        }
    }
}

struct Linked {
    sandbox: Arc<Sandboxed>,
    link: Arc<Link>,
    published: Arc<Mutex<Vec<Event>>>,
    reading: thread::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

/// Sandbox `m` linked through a scripted far end, whose answers are set
/// before its hello.
fn linked(answers: &[(&str, Answer)]) -> Linked {
    linked_as(answers, false)
}

/// [`linked`] for a sandbox another host owns when `attached`.
fn linked_as(answers: &[(&str, Answer)], attached: bool) -> Linked {
    let dir = tempfile::tempdir().unwrap();
    let mut sandbox = super::tests::sandbox("m");
    sandbox.attached = attached;
    sandbox.directory = dir.path().into();
    let published = Arc::new(Mutex::new(Vec::new()));
    let links = Arc::new(Links {
        links: Mutex::default(),
        publish: Box::new({
            let published = published.clone();
            move |event| published.lock().unwrap().push(event.clone())
        }),
        config: None,
    });
    let link = Arc::new(Link::new(sandbox));
    let (near, far) = UnixStream::pair().unwrap();
    let mut answers: HashMap<String, Answer> = answers
        .iter()
        .map(|(method, answer)| ((*method).to_owned(), answer.clone()))
        .collect();
    // The host files a sandbox's projects through the areas above; none here.
    answers
        .entry("list_projects".into())
        .or_insert_with(|| Err("not here".into()));
    answers
        .entry("agent_notes".into())
        .or_insert_with(|| Ok(json!({"notes": []})));
    let scripted = Arc::new(Sandboxed {
        up: Mutex::new(far.try_clone().unwrap()),
        asked: Mutex::default(),
        answers: Mutex::new(answers),
        held: Mutex::default(),
    });
    {
        let scripted = scripted.clone();
        vendetta_instance::spawn(move || scripted.serve(far));
    }
    scripted.line(&Up::Other(FromSandbox::Hello(Hello {
        protocol: LINK_PROTOCOL,
        version: "1".into(),
        sandbox: "m".into(),
        providers: vec!["claude".into()],
    })));
    let (conn, reading) = open(
        Carrier::Stream(near.try_clone().unwrap()),
        near.try_clone().unwrap(),
        Box::new(near),
    );
    *link.conn.lock().unwrap() = Some(conn.clone());
    let reading = {
        let link = link.clone();
        vendetta_instance::spawn(move || read(link, links, conn, reading))
    };
    Linked {
        sandbox: scripted,
        link,
        published,
        reading,
        _dir: dir,
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn running(linked: &Linked) {
    wait("the sandbox to run", || {
        linked.link.known().state == Some(SandboxState::Running)
    });
}

#[test]
fn a_linked_sandbox_runs_once_its_agents_are_read_and_its_refusals_reach_the_caller() {
    let agent = json!({"process_key": "a", "title": "groceries"});
    let linked = linked(&[
        ("list_agents", Ok(json!({"agents": [agent]}))),
        ("teams", Ok(json!({"teams": [{"name": "t"}]}))),
        ("refuse", Err("sandbox says no".into())),
    ]);
    running(&linked);
    let (agents, _) = linked.link.agents_and_teams();
    assert_eq!(agents, [agent]);
    wait("its teams", || !linked.link.agents_and_teams().1.is_empty());
    assert!(linked.link.history_read());
    // Subscribed on the event channel to every topic a sandbox has.
    let topics = &linked.sandbox.asked("subscribe")[0]["topics"];
    assert!(
        topics
            .as_array()
            .is_some_and(|topics| topics.contains(&json!("activity"))),
        "{topics}"
    );
    assert!(linked.published.lock().unwrap().contains(&Event::Sandboxes));
    // Its refusal is certain; its answer and an op's reach the caller.
    let error = linked
        .link
        .call("refuse", json!({}), Duration::from_secs(5))
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("sandbox says no"),
        "{error:#}"
    );
    assert!(!vendetta_protocol_rt::uncertain(&error));
    assert_eq!(
        linked
            .link
            .call("teams", json!({}), Duration::from_secs(5))
            .unwrap(),
        json!({"teams": [{"name": "t"}]})
    );
    linked.link.op(Op::Ping).unwrap();
}

#[test]
fn a_sandbox_event_rereads_what_it_names_and_publishes_the_change() {
    let linked = linked(&[]);
    running(&linked);
    linked.published.lock().unwrap().clear();
    let agent = json!({"process_key": "b"});
    linked
        .sandbox
        .answer("list_agents", Ok(json!({"agents": [agent]})));
    linked.sandbox.event(Event::Agents);
    wait("the new agent", || {
        linked.link.agents_and_teams().0 == [agent.clone()]
    });
    wait("the change published", || {
        linked.published.lock().unwrap().contains(&Event::Agents)
    });
    // A transcript's event passes on as the sandbox's own key.
    let inner = vendetta_protocol::process_key("boot", "claude", 7, "9");
    linked.sandbox.event(Event::Transcript {
        process_key: inner.clone(),
    });
    let outer = vendetta_protocol::sandbox_key("m", &inner).unwrap();
    wait("the transcript event", || {
        linked
            .published
            .lock()
            .unwrap()
            .contains(&Event::Transcript {
                process_key: outer.clone(),
            })
    });
}

#[test]
fn a_sandboxes_activity_is_queued_under_its_keys_and_what_came_before_the_link_is_not() {
    let entry = |seq: u64, inner: &str| {
        serde_json::to_value(ActivityEntry {
            seq,
            kind: ActivityKind::Finished,
            conversation_key: inner.into(),
            process_key: vendetta_protocol::process_key("boot", "claude", 7, "9"),
            provider: "claude".into(),
            text: "done".into(),
            ..ActivityEntry::default()
        })
        .unwrap()
    };
    let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "9", "c1");
    let linked = linked(&[(
        "activity",
        Ok(json!({"seq": 3, "events": [entry(3, &inner)]})),
    )]);
    running(&linked);
    wait("the first activity read", || {
        !linked.sandbox.asked("activity").is_empty()
    });
    assert!(take_activity().is_empty(), "an entry from before the link");
    // A later one is news, under the sandbox's keys; one whose key is no
    // agent's is dropped.
    linked.sandbox.answer(
        "activity",
        Ok(json!({"seq": 5, "events": [entry(4, &inner), entry(5, "not a key")]})),
    );
    linked.sandbox.event(Event::Activity { seq: 5 });
    let mut taken = Vec::new();
    wait("the new entry", || {
        taken.extend(take_activity());
        !taken.is_empty()
    });
    assert_eq!(taken.len(), 1, "{taken:?}");
    assert_eq!(taken[0].kind, ActivityKind::Finished);
    assert_eq!(
        vendetta_protocol::sandbox_identity(&taken[0].conversation_key),
        Some(("m", inner.as_str()))
    );
    // Read on from the last number.
    assert!(
        linked
            .sandbox
            .asked("activity")
            .iter()
            .any(|params| params["after"] == 3)
    );
    // A restarted worker's numbers may have passed the last one read already:
    // all it has is news.
    let from_start = || {
        let asked = linked.sandbox.asked("activity");
        asked.iter().filter(|params| params["after"] == 0).count()
    };
    let before = from_start();
    linked.sandbox.answer(
        "activity",
        Ok(json!({"seq": 6, "began_ms": 9, "events": [entry(1, &inner), entry(6, &inner)]})),
    );
    linked.sandbox.event(Event::Activity { seq: 6 });
    let mut taken = Vec::new();
    wait("the restarted worker's entries", || {
        taken.extend(take_activity());
        !taken.is_empty()
    });
    assert_eq!(taken.len(), 2, "{taken:?}");
    assert_eq!(from_start(), before + 1);
}

#[test]
fn a_new_link_reads_nothing_else_until_it_has_its_activitys_number() {
    let linked = linked(&[("activity", Err("busy".into()))]);
    wait("a first read that fails", || {
        !linked.sandbox.asked("activity").is_empty()
    });
    // An event has it try again at once.
    linked.sandbox.event(Event::Agents);
    wait("the read tried again", || {
        linked.sandbox.asked("activity").len() > 1
    });
    assert!(linked.sandbox.asked("list_agents").is_empty());
    linked
        .sandbox
        .answer("activity", Ok(json!({"seq": 3, "events": []})));
    linked.sandbox.event(Event::Agents);
    running(&linked);
}

#[test]
fn a_turn_that_ends_while_a_new_links_listings_are_read_is_news() {
    let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "9", "c1");
    let process_key = vendetta_protocol::process_key("boot", "claude", 7, "9");
    let linked = linked(&[
        ("activity", Ok(json!({"seq": 3, "events": []}))),
        ("list_agents", Err(HELD.into())),
    ]);
    wait("its listing asked for", || {
        !linked.sandbox.asked("list_agents").is_empty()
    });
    let ended = ActivityEntry {
        seq: 4,
        kind: ActivityKind::Finished,
        conversation_key: inner.clone(),
        process_key: process_key.clone(),
        provider: "claude".into(),
        text: "done".into(),
        ..ActivityEntry::default()
    };
    linked
        .sandbox
        .answer("activity", Ok(json!({"seq": 4, "events": [ended]})));
    linked.sandbox.answer(
        "agent_notes",
        Ok(json!({"notes": [{"id": 1, "conversation_key": inner, "text": "written meanwhile"}]})),
    );
    linked.sandbox.release(
        "list_agents",
        json!({"agents": [{"process_key": process_key, "conversation_key": inner}]}),
    );
    running(&linked);
    let mut taken = Vec::new();
    wait("the turn that ended meanwhile", || {
        taken.extend(take_activity());
        !taken.is_empty()
    });
    assert_eq!(taken[0].text, "done", "{taken:?}");
    wait("the note written meanwhile", || {
        vendetta_agents::agents::annotations::notes()
            .notes
            .iter()
            .any(|note| note.text == "written meanwhile")
    });
}

#[test]
fn a_sandboxs_note_for_its_own_chat_shows_on_the_host_and_one_for_another_agent_does_not() {
    let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "9", "c1");
    let host_chat = vendetta_protocol::conversation_key("hostboot", "claude", 8, "5", "h1");
    let process = vendetta_protocol::process_key("boot", "claude", 7, "9");
    let agent = json!({"process_key": process,
        "conversation_key": inner, "annotations": {"claude": {"reload_pending": true}}});
    let unnamed = json!({"process_key": vendetta_protocol::process_key("boot", "claude", 7, "10")});
    let process = vendetta_protocol::process_key("boot", "claude", 7, "10");
    let linked = linked(&[
        ("list_agents", Ok(json!({"agents": [agent, unnamed]}))),
        (
            "agent_notes",
            Ok(json!({"notes": [
            {"id": 4, "conversation_key": inner, "text": "from before the link"}]})),
        ),
    ]);
    running(&linked);
    wait("the first notes read", || {
        !linked.sandbox.asked("agent_notes").is_empty()
    });
    // Its worker's annotations arrive with its listing, keys as the sandbox has them.
    assert_eq!(
        linked.link.agents_and_teams().0[0]["annotations"]["claude"]["reload_pending"],
        true
    );
    let wrapped = vendetta_protocol::sandbox_key("m", &inner).unwrap();
    let told = |text: &str| {
        vendetta_agents::agents::annotations::notes()
            .notes
            .iter()
            .any(|note| note.conversation_key == wrapped && note.text == text)
    };
    assert!(!told("from before the link"), "a note from before the link");
    linked.sandbox.answer(
        "agent_notes",
        Ok(json!({"notes": [
            {"id": 4, "conversation_key": inner, "text": "from before the link"},
            {"id": 5, "conversation_key": inner, "text": "Reloaded to pick up new tools from the admin"},
            {"id": 6, "conversation_key": host_chat, "text": "written on a host chat"},
            {"id": 7, "conversation_key": wrapped, "text": "already wrapped"},
            {"id": 8, "conversation_key": inner, "text": "two\nlines"},
            {"id": 9, "conversation_key": process, "text": "before its conversation was named"}]})),
    );
    linked.sandbox.event(Event::Notes);
    wait("the reload note on the host", || {
        told("Reloaded to pick up new tools from the admin")
    });
    wait("Notes published", || {
        linked.published.lock().unwrap().contains(&Event::Notes)
    });
    // A chat whose provider has not named its conversation is keyed by its process.
    wait("the note of a chat not yet named", || {
        vendetta_agents::agents::annotations::notes()
            .notes
            .iter()
            .any(|note| {
                note.conversation_key == vendetta_protocol::sandbox_key("m", &process).unwrap()
                    && note.text == "before its conversation was named"
            })
    });
    let all = vendetta_agents::agents::annotations::notes().notes;
    for refused in ["written on a host chat", "already wrapped", "two\nlines"] {
        assert!(
            all.iter().all(|note| note.text != refused),
            "{refused} was taken"
        );
    }
    // The host's own chat stays unwritten, under any key.
    assert!(all.iter().all(|note| note.conversation_key != host_chat));
}

#[test]
fn a_call_whose_link_ends_is_uncertain_never_resent_and_the_sandbox_unreachable() {
    let linked = linked(&[]);
    running(&linked);
    let link = linked.link.clone();
    let held =
        vendetta_instance::spawn(move || link.call("hold", json!({}), Duration::from_secs(30)));
    wait("the held call to reach the sandbox", || {
        !linked.sandbox.asked("hold").is_empty()
    });
    let _ = linked
        .sandbox
        .up
        .lock()
        .unwrap()
        .shutdown(std::net::Shutdown::Both);
    let error = held.join().unwrap().unwrap_err();
    assert!(vendetta_protocol_rt::uncertain(&error), "{error:#}");
    linked.reading.join().unwrap();
    assert_eq!(linked.sandbox.asked("hold").len(), 1);
    assert_eq!(linked.link.known().state, Some(SandboxState::Unreachable));
    let error = linked
        .link
        .call("teams", json!({}), Duration::from_secs(1))
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("sandbox_unreachable: m's link is down"),
        "{error:#}"
    );
}

#[test]
fn a_closed_event_channel_ends_the_link() {
    let linked = linked(&[]);
    running(&linked);
    linked.sandbox.line(&Up::Closed {
        c: EVENTS,
        error: Some("gone".into()),
    });
    linked.reading.join().unwrap();
    let known = linked.link.known();
    assert_eq!(known.state, Some(SandboxState::Unreachable));
    assert!(
        known
            .error
            .is_some_and(|error| error.contains("event channel closed")),
    );
}

#[test]
fn the_owning_host_brings_a_sandbox_to_its_global_manager_updates_setting_and_an_attached_one_does_not()
 {
    // This host's global setting is off; both sandboxes say on.
    assert!(!vendetta_agents::agents::teams::current().team_updates);
    let theirs = [("teams", Ok(json!({"teams": [], "team_updates": true})))];
    let owned = linked_as(&theirs, false);
    let attached = linked_as(&theirs, true);
    running(&owned);
    running(&attached);
    wait("the owned sandbox is told", || {
        !owned.sandbox.asked("set_team_updates").is_empty()
    });
    assert_eq!(
        owned.sandbox.asked("set_team_updates")[0],
        json!({"on": false})
    );
    // The attached one has read its teams, and is left to its own host.
    wait("its teams read", || {
        !attached.sandbox.asked("teams").is_empty()
    });
    attached.link.mark_teams();
    wait("its teams read again", || {
        attached.sandbox.asked("teams").len() > 1
    });
    assert!(attached.sandbox.asked("set_team_updates").is_empty());
    attached.link.sync_team_updates();
    assert!(attached.sandbox.asked("set_team_updates").is_empty());
}

#[test]
fn a_failed_push_of_the_global_setting_waits_before_trying_again_unless_the_host_moved() {
    let linked = linked(&[
        ("teams", Ok(json!({"teams": [], "team_updates": true}))),
        ("set_team_updates", Err("busy".into())),
    ]);
    running(&linked);
    wait("the first push", || {
        !linked.sandbox.asked("set_team_updates").is_empty()
    });
    // Its refreshes go on, and the push is not made again for a while.
    linked.sandbox.event(Event::Teams);
    wait("its teams read again", || {
        linked.sandbox.asked("teams").len() > 1
    });
    linked.sandbox.event(Event::Teams);
    wait("its teams read once more", || {
        linked.sandbox.asked("teams").len() > 2
    });
    assert_eq!(linked.sandbox.asked("set_team_updates").len(), 1);
    // A change of the host's setting tries at once.
    linked.link.mark_teams();
    wait("the push again", || {
        linked.sandbox.asked("set_team_updates").len() > 1
    });
}

#[test]
fn a_teams_read_that_failed_is_made_again_while_other_events_come() {
    // SAFETY: nextest runs each test in a process of its own; nothing else reads the environment here.
    unsafe { std::env::set_var("VENDETTA_TEST_LINK_REFRESH_MS", "400") };
    let linked = linked(&[("teams", Err("busy".into()))]);
    running(&linked);
    wait("the first teams read", || {
        !linked.sandbox.asked("teams").is_empty()
    });
    let first = linked.sandbox.asked("teams").len();
    // Agents events keep coming, each read before the next; the full refresh
    // that is due reads teams again regardless.
    let deadline = Instant::now() + Duration::from_secs(10);
    while linked.sandbox.asked("teams").len() <= first {
        assert!(Instant::now() < deadline, "the read was not tried again");
        let before = linked.sandbox.asked("list_agents").len();
        linked.sandbox.event(Event::Agents);
        wait("the agents read", || {
            linked.sandbox.asked("list_agents").len() > before
        });
    }
}

/// A sandbox's conversation, by its worker's key.
fn chat(session: &str) -> String {
    vendetta_protocol::conversation_key("", "claude", 0, "", session)
}

/// A turn of the group member `inner` names in sandbox `m`, as its keeper
/// calls it: with `resume`, and with its text when `text`.
fn turn(inner: &str, turn: u64, text: bool, resume: Option<Resume>) -> GroupTurnStart {
    GroupTurnStart {
        agent: sandbox_key("m", inner).unwrap(),
        member: Member {
            group: "g".into(),
            no: 1,
            place: Place::Own {},
        },
        turn: format!("{turn:016x}"),
        conversation: inner.into(),
        text: text.then(|| "Go".into()),
        files: Vec::new(),
        resume,
    }
}

/// The host passes `args` on to its sandbox, which `start` starts.
fn passes(
    linked: &Linked,
    args: &GroupTurnStart,
    start: impl FnOnce() -> Result<()>,
) -> Result<TurnStarted> {
    let within = GroupTurnStart {
        agent: args.conversation.clone(),
        ..args.clone()
    };
    groups::turn_on(&linked.link, args, &within, true, start)
}

fn unstarted() -> Result<()> {
    panic!("the sandbox runs")
}

/// Runs `test` with a state folder of its own.
fn with_state(name: &str, test: impl FnOnce()) {
    let dir = tempfile::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new(name);
    instance.set_var("XDG_STATE_HOME", dir.path());
    instance.run(test);
}

fn taken() -> Answer {
    Ok(json!({"taken": true}))
}

fn refused(why: Why) -> Answer {
    Ok(json!({"rejected": true, "reason": why}))
}

#[test]
fn only_its_sandbox_says_of_a_turn_that_was_passed_on_that_nothing_was_sent() {
    with_state("passed-turns", || {
        let runs = Ok(json!({"agent": {"process_key": "p"}}));
        let linked = linked(&[("agent_known", runs), ("group_turn_start", taken())]);
        running(&linked);
        let ask = |n, text| passes(&linked, &turn(&chat("s1"), n, text, None), unstarted);
        let asked = || linked.sandbox.asked("group_turn_start");
        let noted = |n: u64| {
            let groups = group_members::current();
            groups.turn(&format!("{n:016x}")).map(|turn| turn.state)
        };
        let answers = |answer| linked.sandbox.answer("group_turn_start", answer);
        assert!(ask(1, true).unwrap().taken);
        assert_eq!(noted(1), Some(State::Sending));
        // Again, with its text or without: the sandbox is only asked.
        for text in [true, false] {
            assert!(ask(1, text).unwrap().taken);
            let last = asked().pop().unwrap();
            assert!(last["text"].is_null() && last["resume"].is_null(), "{last}");
        }
        // It may have the turn: the host does not know, and says so.
        answers(Ok(json!("half an answ")));
        let error = ask(2, true).unwrap_err();
        assert!(vendetta_protocol_rt::uncertain(&error), "{error:#}");
        assert_eq!(noted(2), Some(State::Sending));
        // The sandbox's refusal is for good, and needs it no more.
        answers(refused(Why::Unsent));
        assert_eq!(ask(2, false).unwrap().reason, Some(Why::Unsent));
        assert_eq!(noted(2), Some(State::Rejected));
        answers(Err("sandbox says no".into()));
        assert_eq!(ask(2, false).unwrap().reason, Some(Why::Unsent));
        // It answered that it did nothing: sent later under the same ID.
        ask(3, true).unwrap_err();
        assert_eq!(noted(3), None);
        // Stopped while its call was on its way, which failed: it never goes.
        answers(Err(HELD.into()));
        let sent = asked().len();
        let (link, args) = (linked.link.clone(), turn(&chat("s1"), 6, true, None));
        let call =
            vendetta_instance::spawn(move || groups::turn_on(&link, &args, &args, true, unstarted));
        wait("the call is on its way", || asked().len() > sent);
        group_members::update(|groups| {
            groups.turn_mut(&format!("{:016x}", 6)).unwrap().stopped = true;
            Ok(())
        })
        .unwrap();
        linked
            .sandbox
            .release_as("group_turn_start", Err("sandbox says no".into()));
        call.join().unwrap().unwrap_err();
        assert_eq!(ask(6, true).unwrap().reason, Some(Why::Stopped));
        assert_eq!(asked().len(), sent + 1);
        // Asked about alone, and out of reach: nothing is recorded.
        ask(4, false).unwrap_err();
        assert_eq!(noted(4), None);
        answers(taken());
        assert!(ask(3, true).unwrap().taken);
        // One that left gets no more, whatever its sandbox still has.
        let args = turn(&chat("s1"), 5, true, None);
        let left = groups::turn_on(&linked.link, &args, &args, false, unstarted).unwrap();
        assert_eq!(left.reason, Some(Why::NotMember));
        assert!(asked().iter().all(|call| call["turn"] != args.turn));
        // Another member's call learns nothing.
        let mut other = turn(&chat("s1"), 1, false, None);
        other.member.no = 2;
        passes(&linked, &other, unstarted).unwrap_err();
    });
}

#[test]
fn a_sandboxes_agent_starts_only_by_a_word_its_host_claims_the_start_with() {
    with_state("sandbox-resume", || {
        let linked = linked(&[("group_turn_start", refused(Why::Exited))]);
        running(&linked);
        let inner = chat("s1");
        let bound = |change: &dyn Fn(&mut Declared)| {
            let mut agent = Declared {
                folder: "/p".into(),
                id: "a".into(),
                provider: "claude".into(),
                cwd: "/p".into(),
                process_key: None,
                conversation_key: sandbox_key("m", &inner),
                session_id: Some("s1".into()),
                paused: false,
                idle_stopped: false,
                failed: None,
                superseded: false,
                untrusted: false,
                starting: None,
                place: None,
                spec: Spec::default(),
            };
            change(&mut agent);
            bindings::update(|store| {
                store.agents = vec![agent.clone()];
                Ok(())
            })
            .unwrap();
            agent
        };
        let now = || bindings::store().unwrap().agents[0].clone();
        let asked = || linked.sandbox.asked("group_turn_start").len();
        let mut n = 0;
        let mut ask = |resume| {
            n += 1;
            let answer = passes(&linked, &turn(&inner, n, true, resume), unstarted).unwrap();
            answer.reason
        };
        let (person, owner) = (Some(Resume::Person), Some(Resume::Owner));
        // Paused: the sandbox, which knows nothing of it, is not asked.
        let paused = bound(&|agent| agent.paused = true);
        assert_eq!([ask(None), ask(person)], [Some(Why::Paused); 2]);
        assert_eq!((now(), asked()), (paused.clone(), 0));
        // The owner's word does, and the pause stays when nothing started.
        assert_eq!(ask(owner), Some(Why::Exited));
        assert_eq!((now(), asked()), (paused, 1));
        linked.sandbox.answer("group_turn_start", taken());
        assert_eq!(ask(owner), None);
        assert!(!now().paused && now().starting.is_some());
        let last = linked.sandbox.asked("group_turn_start").pop().unwrap();
        assert_eq!(last["resume"], json!("owner"));
        // Its start is under way, whoever asks.
        assert_eq!(
            [ask(None), ask(person), ask(owner)],
            [Some(Why::Starting); 3]
        );
        // Stopped while idle: any person's word starts it, an agent's none.
        bound(&|agent| agent.idle_stopped = true);
        assert_eq!([ask(None), ask(person)], [Some(Why::Exited), None]);
        assert!(!now().idle_stopped && now().starting.is_some());
        // Running, it needs no start: the sandbox gets no word to start one.
        bound(&|agent| agent.paused = true);
        let runs = Ok(json!({"agent": {"process_key": "p"}}));
        linked.sandbox.answer("agent_known", runs);
        assert_eq!(ask(owner), None);
        assert!(now().paused);
        let last = linked.sandbox.asked("group_turn_start").pop().unwrap();
        assert!(last["resume"].is_null(), "{last}");
    });
}

#[test]
fn a_stopped_sandbox_starts_only_for_a_word() {
    with_state("stopped-sandbox", || {
        let linked = linked(&[("group_turn_start", taken())]);
        running(&linked);
        let known = linked.link.known();
        let stops = || {
            linked.link.known.lock().unwrap().state = Some(SandboxState::Stopped);
        };
        stops();
        let agents = passes(&linked, &turn(&chat("s1"), 1, true, None), unstarted).unwrap();
        assert_eq!(agents.reason, Some(Why::Exited));
        let fails = || -> Result<()> { bail!("no container runtime") };
        let args = turn(&chat("s1"), 2, true, Some(Resume::Person));
        assert_eq!(
            passes(&linked, &args, fails).unwrap().reason,
            Some(Why::Exited)
        );
        let starts = || {
            *linked.link.known.lock().unwrap() = known.clone();
            Ok(())
        };
        let args = turn(&chat("s1"), 3, true, Some(Resume::Person));
        assert!(passes(&linked, &args, starts).unwrap().taken);
        let last = linked.sandbox.asked("group_turn_start").pop().unwrap();
        assert_eq!(last["resume"], json!("person"));
    });
}

#[test]
fn a_sandbox_is_told_of_its_group_members_once_also_one_too_old_to_have_any() {
    for (answer, told) in [
        (Ok(json!({})), true),
        (Err("Unknown tool: group_leave".to_owned()), true),
        (
            Err("Saved group memberships are unreadable".to_owned()),
            false,
        ),
    ] {
        let linked = linked(&[("group_leave", answer.clone())]);
        running(&linked);
        let kept = || linked.link.group_members.lock().unwrap().kept.clone();
        assert_eq!(linked.sandbox.asked("group_leave")[0], json!({"kept": []}));
        assert_eq!(kept(), told.then(Vec::new), "{answer:?}");
        // The one that failed is told again once its retry is due.
        linked.link.group_members.lock().unwrap().failed = None;
        linked.link.sync_group_members();
        let asked = linked.sandbox.asked("group_leave").len();
        assert_eq!(asked == 1, told, "{answer:?}");
    }
}
