//! The host's link against a scripted sandbox in this process: a socket pair
//! for the reporter's pipe, the far end answering as a sandbox's worker would.

use super::*;
use host_calls::Sent;
use std::{collections::HashSet, io::Write, os::unix::net::UnixStream};
use vendetta_protocol::rpc::activity::{ActivityEntry, ActivityKind};

mod chats;
mod saved;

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
    /// The host's channels that are open here.
    open: Mutex<HashSet<u32>>,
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

    /// Ends channel `c` and says so, as a reporter does; nothing for one that is not open.
    fn close(&self, c: u32, error: Option<String>) {
        if self.open.lock().unwrap().remove(&c) {
            self.line(&Up::Closed { c, error });
        }
    }

    fn event(&self, event: Event) {
        self.frame(EVENTS, &Frame::Event { seq: 1, event });
    }

    fn answer(&self, method: &str, answer: Answer) {
        self.answers.lock().unwrap().insert(method.into(), answer);
    }

    /// Answers `method`'s held requests, and those to come, with `result`.
    fn release(&self, method: &str, result: Value) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(method.into(), Ok(result.clone()));
        let (held, other) = std::mem::take(&mut *self.held.lock().unwrap())
            .into_iter()
            .partition(|(held, ..)| held == method);
        *self.held.lock().unwrap() = other;
        for (_, c, id) in held {
            let result = Some(result.clone());
            self.frame(
                c,
                &Frame::Response {
                    id,
                    result,
                    error: None,
                },
            );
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
                Ok(Down::Open { c }) => {
                    if !self.open.lock().unwrap().insert(c) {
                        let error = Some("Channel in use".into());
                        self.line(&Up::Closed { c, error });
                    }
                }
                Ok(Down::Close { c }) => self.close(c, None),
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
    sandbox.directory = dir.path().join("m");
    std::fs::create_dir(&sandbox.directory).unwrap();
    let published = Arc::new(Mutex::new(Vec::new()));
    let links = Arc::new(Links {
        links: Mutex::default(),
        publish: Box::new({
            let published = published.clone();
            move |event| published.lock().unwrap().push(event.clone())
        }),
        config: None,
        chats: Default::default(),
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
        open: Mutex::default(),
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
fn a_page_is_read_in_its_sandbox_and_its_copy_only_while_the_sandbox_says_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let pages = dir.path().join("vendetta/pages");
    std::fs::create_dir_all(&pages).unwrap();
    std::fs::write(pages.join("m--plan.html"), "old").unwrap();
    let instance = vendetta_instance::Instance::new("a sandbox's pages");
    instance.set_var("XDG_STATE_HOME", dir.path());
    instance.set_var("VENDETTA_TEST_FLEET_PAGE_MS", "200");
    let _entered = instance.enter();
    let linked = linked(&[("read_page", Ok(json!({"page": "plan", "data": "bmV3"})))]);
    running(&linked);
    let read = |page: &str| {
        let asked = vendetta_protocol::rpc::people::ReadPage {
            page: page.into(),
            at: None,
        };
        super::super::route::read_page(&linked.link, format!("m--{page}"), asked)
            .map(|page| serde_json::to_value(page).unwrap())
            .map_err(|error| error.to_string())
    };
    let copy = Ok(json!({"page": "m--plan", "data": "b2xk", "copy": true, "sandbox": "m"}));
    let fresh = json!({"page": "m--plan", "data": "bmV3", "sandbox": "m"});
    assert_eq!(read("plan"), Ok(fresh));
    // That the page is gone is the answer, whatever is kept here.
    linked
        .sandbox
        .answer("read_page", Err("No page plan".into()));
    assert_eq!(read("plan"), Err("No page plan".into()));
    linked.sandbox.answer("read_page", Err(HELD.into()));
    assert_eq!(read("plan"), copy);
    assert_eq!(
        read("other"),
        Err("sandbox_unreachable: m did not answer".into())
    );
}

#[test]
fn a_page_state_its_sandbox_leaves_unanswered_is_told_as_that() {
    let instance = vendetta_instance::Instance::new("a sandbox's page state");
    instance.set_var("VENDETTA_TEST_FLEET_PAGE_MS", "200");
    let _entered = instance.enter();
    let linked = linked(&[
        ("page_state", Err(HELD.into())),
        ("save_page_state", Err(HELD.into())),
    ]);
    running(&linked);
    use super::super::route::page_state;
    use vendetta_protocol::rpc::people::{ReadPageState, SavePageState};
    let page = || "log".to_owned();
    let read = page_state(
        &linked.link,
        &ReadPageState {
            page: page(),
            ..Default::default()
        },
    );
    let saved = page_state(
        &linked.link,
        &SavePageState {
            page: page(),
            ..Default::default()
        },
    );
    // The code goes with it over the socket and past another worker.
    for error in [read.map(drop), saved.map(drop)] {
        let error = error.unwrap_err().to_string();
        assert_eq!(error, "worker_uncertain: m did not answer");
        assert!(vendetta_protocol_rt::unanswered(&anyhow::anyhow!(error)));
    }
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
fn a_call_the_sandbox_holds_no_more_ends_here_once_it_says_what_it_holds() {
    let linked = linked(&[]);
    running(&linked);
    let serving = &linked.link.serving;
    let calls: Vec<_> = (1..=4).map(|call| serving.begin(call)).collect();
    let ended = || -> Vec<bool> {
        let ended = calls.iter().map(|call| &call.ended);
        ended.map(|ended| ended.load(Ordering::Acquire)).collect()
    };
    calls[2].finishes();
    let resync = |answer: Value| {
        let before = linked.sandbox.asked("host_calls").len();
        linked.sandbox.answer("host_calls", Ok(answer));
        linked.sandbox.event(Event::Resync);
        wait("what it holds asked", || {
            linked.sandbox.asked("host_calls").len() > before
        });
    };
    // Without `taken`, 9 alone says the answer was read.
    let taken = |call: u64| {
        linked
            .sandbox
            .asked("host_take")
            .contains(&json!({"call": call}))
    };
    resync(json!({"calls": [9]}));
    wait("the untaken call taken", || taken(9));
    assert_eq!(ended(), [false; 4], "an older image does not say");
    resync(json!({"calls": [2, 10], "taken": [1]}));
    wait("the next one taken", || taken(10));
    assert_eq!(ended(), [false, false, false, true], "3 is a save");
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

#[test]
fn only_a_stopped_or_removed_sandboxs_prompts_are_gone_and_a_hung_one_hides_no_others() {
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: nextest runs each test in its own process; set before any thread.
    unsafe {
        std::env::set_var("XDG_STATE_HOME", dir.path());
        std::env::set_var("VENDETTA_TEST_SANDBOX_PROMPTS_MS", "300");
    }
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "").unwrap();
    let prompt = json!({"prompt": "7", "conversation_key": "vendetta:conversation:v1/6:claude/1:a",
        "changed_ms": 1, "origin": {"kind": "owner"}, "text_hash": "h"});
    let (hung, refusing, answering) = (linked(&[]), linked(&[]), linked(&[]));
    // Linking reads its prompts too: these answers come after.
    for (sandbox, answer) in [
        (&hung, Err(HELD.into())),
        (&refusing, Err("not now".into())),
        (&answering, Ok(json!({"prompts": [prompt]}))),
    ] {
        running(sandbox);
        sandbox.sandbox.answer("prompts", answer);
    }
    let away = |state, read| {
        let link = Link::new(super::tests::sandbox("m"));
        link.known.lock().unwrap().state = state;
        link.read.store(read, Ordering::Release);
        Arc::new(link)
    };
    let links = || Links {
        chats: Default::default(),
        links: Mutex::new(HashMap::from([
            ("hung".to_owned(), hung.link.clone()),
            ("refusing".to_owned(), refusing.link.clone()),
            ("answering".to_owned(), answering.link.clone()),
            ("unread".to_owned(), away(None, false)),
            (
                "unlinked".to_owned(),
                away(Some(SandboxState::Running), true),
            ),
            (
                "updating".to_owned(),
                away(Some(SandboxState::Updating), true),
            ),
            (
                "unusable".to_owned(),
                away(Some(SandboxState::Unavailable), true),
            ),
            (
                "stopped".to_owned(),
                away(Some(SandboxState::Stopped), true),
            ),
            ("unfinished".to_owned(), away(None, true)),
        ])),
        publish: Box::new(|_| {}),
        config: Some(config.clone()),
    };
    let ids: Vec<String> = [
        "answering",
        "hung",
        "refusing",
        "removed",
        "stopped",
        "unfinished",
        "unlinked",
        "unread",
        "unusable",
        "updating",
    ]
    .map(|name| vendetta_protocol::sandbox_prompt(name, "7"))
    .to_vec();
    let ask = || super::super::route::prompts_of(&links(), &ids);
    let (listed, unanswered) = ask();
    let listed: Vec<_> = listed.into_iter().map(|prompt| prompt.prompt).collect();
    assert_eq!(listed, ["answering:7"]);
    let unknown = [
        "hung:7",
        "refusing:7",
        "unlinked:7",
        "unread:7",
        "unusable:7",
        "updating:7",
    ];
    assert_eq!(unanswered, unknown);
    // While the settings cannot be read, nothing says one was removed.
    std::fs::write(&config, "not toml").unwrap();
    let (_, unanswered) = ask();
    assert!(
        unanswered.contains(&"removed:7".to_owned()),
        "{unanswered:?}"
    );
}

/// Hands `answer` over for call 7, which was taken over a connection now gone, or over
/// the link's own when `same`.
fn hands_over(linked: &Linked, same: bool, ended: bool) -> host_calls::Sent {
    let ours = linked.link.conn.lock().unwrap().clone().unwrap();
    let last = {
        let (near, _far) = UnixStream::pair().unwrap();
        let carrier = Carrier::Stream(near.try_clone().unwrap());
        open(carrier, near.try_clone().unwrap(), Box::new(near)).0
    };
    let over = host_calls::HandOver {
        link: &linked.link,
        call: 7,
        took: if same { &ours } else { &last },
        ended: &AtomicBool::new(ended),
        until: Instant::now() + Duration::from_secs(1),
    };
    over.send(&mut vendetta_secrets::Handing::plain(Ok(json!("v"))))
}

#[test]
fn an_answer_goes_over_another_connection_only_to_a_sandbox_that_says_it_holds_the_call() {
    let linked = linked(&[]);
    running(&linked);
    let sent = || linked.sandbox.asked("host_reply");
    for holds in [
        // An older image: what is waiting there may be another call of that number.
        json!({"calls": [7]}),
        json!({"calls": [], "taken": [8]}),
        json!({"calls": [], "taken": [], "answered": [7]}),
    ] {
        linked.sandbox.answer("host_calls", Ok(holds.clone()));
        let became = hands_over(&linked, false, false);
        let answered = holds["answered"] == json!([7]);
        assert_eq!(became == Sent::Taken, answered, "{holds}");
        assert!(sent().is_empty(), "{holds}");
    }
    linked
        .sandbox
        .answer("host_calls", Ok(json!({"calls": [], "taken": [7]})));
    assert_eq!(hands_over(&linked, false, true), Sent::Missed);
    assert!(sent().is_empty(), "its caller went");
    assert_eq!(hands_over(&linked, false, false), Sent::Taken);
    assert_eq!(sent(), [json!({"call": 7, "result": "v"})]);
    // Over the one it was taken on there is nothing to ask.
    let asked = linked.sandbox.asked("host_calls").len();
    assert_eq!(hands_over(&linked, true, false), Sent::Taken);
    assert_eq!(sent().len(), 2);
    assert_eq!(linked.sandbox.asked("host_calls").len(), asked);
}

#[test]
fn an_answer_the_sandbox_refused_for_now_is_sent_again_and_one_for_a_gone_call_is_not() {
    let linked = linked(&[("host_reply", Err("host_gone: no such call".into()))]);
    running(&linked);
    let sent = || linked.sandbox.asked("host_reply").len();
    assert_eq!(hands_over(&linked, true, false), Sent::Missed);
    assert_eq!(sent(), 1);
    linked.sandbox.answer("host_reply", Err("busy".into()));
    assert_eq!(hands_over(&linked, true, false), Sent::Missed);
    assert!(sent() > 2, "{}", sent());
}

#[test]
fn an_answer_that_may_have_arrived_is_sent_again_only_while_the_sandbox_waits_for_it() {
    for (holds, sent, became) in [
        (
            json!({"calls": [], "taken": [], "answered": [7]}),
            1,
            Sent::Taken,
        ),
        (json!({"calls": [], "taken": []}), 1, Sent::Unsure),
        (json!({"calls": [7]}), 1, Sent::Unsure),
        (json!({"calls": [], "taken": [7]}), 2, Sent::Taken),
    ] {
        let linked = linked(&[
            ("host_reply", Err(HELD.into())),
            ("host_calls", Ok(holds.clone())),
        ]);
        running(&linked);
        thread::scope(|scope| {
            let over = scope.spawn(|| hands_over(&linked, true, false));
            wait("the answer to reach the sandbox", || {
                !linked.sandbox.held.lock().unwrap().is_empty()
            });
            // Its channel ends before the sandbox says it has it.
            linked.sandbox.answer("host_reply", Ok(json!({})));
            let (_, c, _) = linked.sandbox.held.lock().unwrap().remove(0);
            linked.sandbox.close(c, Some("cut".into()));
            assert_eq!(over.join().unwrap(), became, "{holds}");
        });
        assert_eq!(linked.sandbox.asked("host_reply").len(), sent, "{holds}");
    }
}

/// The first try is late, and ends the call just before the second one comes.
#[test]
fn an_answer_whose_late_first_try_ended_the_call_is_not_taken_for_missed() {
    for (then, became) in [
        (
            json!({"calls": [], "taken": [], "answered": [7]}),
            Sent::Taken,
        ),
        (json!({"calls": [], "taken": []}), Sent::Unsure),
        (json!({"calls": []}), Sent::Unsure),
    ] {
        let linked = linked(&[("host_reply", Err(HELD.into()))]);
        running(&linked);
        // The new link's own question, not this answer's.
        wait("what it holds asked", || {
            !linked.sandbox.asked("host_calls").is_empty()
        });
        let held = || {
            wait("the sandbox to be asked", || {
                !linked.sandbox.held.lock().unwrap().is_empty()
            });
            linked.sandbox.held.lock().unwrap().remove(0)
        };
        thread::scope(|scope| {
            linked.sandbox.answer("host_calls", Err(HELD.into()));
            let over = scope.spawn(|| hands_over(&linked, true, false));
            let (_, c, _) = held();
            let gone = "host_gone: no such call: it ended first";
            linked.sandbox.answer("host_reply", Err(gone.into()));
            linked.sandbox.close(c, Some("cut".into()));
            // It waits still when asked, and has its answer by the second try.
            let (method, c, id) = held();
            assert_eq!(method, "host_calls");
            linked.sandbox.answer("host_calls", Ok(then.clone()));
            let (result, error) = (Some(json!({"calls": [], "taken": [7]})), None);
            linked
                .sandbox
                .frame(c, &Frame::Response { id, result, error });
            assert_eq!(over.join().unwrap(), became, "{then}");
        });
        assert_eq!(linked.sandbox.asked("host_reply").len(), 2);
    }
}

/// The sandbox closed a channel a caller holds: the caller asks nothing more on it, and its
/// number is another's only once it let it go.
#[test]
fn a_lease_the_sandbox_closed_leaves_the_next_channel_alone() {
    const LIMIT: Duration = Duration::from_secs(10);
    let linked = linked(&[("last", Err(HELD.into()))]);
    running(&linked);
    let mut old = linked.link.lease().unwrap();
    let c = old.c;
    thread::scope(|scope| {
        scope.spawn(|| {
            let held = || linked.sandbox.held.lock().unwrap().len() == 1;
            wait("its last call", held);
            linked.sandbox.close(c, None);
        });
        let error = old.call("last", json!({}), LIMIT).unwrap_err();
        assert!(vendetta_protocol_rt::uncertain(&error), "{error:#}");
    });
    // Every other number there is.
    let others: Vec<_> = std::iter::from_fn(|| linked.link.lease().ok()).collect();
    assert!(others.len() > 32);
    assert!(others.iter().all(|other| other.c != c));
    let error = old.call("more", json!({}), LIMIT).unwrap_err();
    assert!(!vendetta_protocol_rt::uncertain(&error), "{error:#}");
    assert!(error.to_string().starts_with("sandbox_unreachable"));
    assert!(linked.sandbox.asked("more").is_empty());
    drop(old);
    let mut next = None;
    wait("its number", || {
        next = linked.link.lease().ok().filter(|next| next.c == c);
        next.is_some()
    });
    next.unwrap().call("next", json!({}), LIMIT).unwrap();
}

/// One the sandbox closed while its holder asked nothing is no call's afterwards.
#[test]
fn a_lease_closed_while_it_was_idle_goes_to_no_other_call() {
    let linked = linked(&[]);
    running(&linked);
    let idle = linked.link.lease().unwrap();
    let (c, conn) = (idle.c, idle.conn().clone());
    linked.sandbox.close(c, None);
    wait("the close", || conn.numbers.is_closed(c));
    drop(idle);
    assert!(!conn.free.lock().unwrap().contains(&c));
    let mut next = linked.link.lease().unwrap();
    next.call("next", json!({}), Duration::from_secs(10))
        .unwrap();
}

/// A sandbox on an earlier version may tell a close twice, the second time when the number is
/// another channel's already: that one is closed there too, so the number serves again.
#[test]
fn a_close_told_twice_leaves_no_channel_open_in_the_sandbox() {
    let linked = linked(&[]);
    running(&linked);
    let first = linked.link.lease().unwrap();
    let (c, conn) = (first.c, first.conn().clone());
    let closed = || wait("the close", || conn.numbers.is_closed(c));
    let on_its_number = || {
        let mut found = None;
        wait("a channel on its number", || {
            let all: Vec<_> = std::iter::from_fn(|| linked.link.lease().ok()).collect();
            found = all.into_iter().find(|lease| lease.c == c);
            found.is_some()
        });
        found.unwrap()
    };
    linked.sandbox.close(c, None);
    closed();
    drop(first);
    let second = on_its_number();
    linked.sandbox.line(&Up::Closed { c, error: None });
    closed();
    drop(second);
    on_its_number()
        .call("next", json!({}), Duration::from_secs(10))
        .unwrap();
}

/// A running sandbox too old for a chat's id says so at the create's check, before a chat opens.
#[test]
fn an_older_sandbox_refuses_a_chats_id_at_the_check() {
    use crate::people::sandboxes::route::takes_chat;
    let raw = "unknown field `chat`, expected one of `provider`, `cwd`";
    let old = linked(&[("create_agent", Err(raw.into()))]);
    running(&old);
    let args = json!({"project": "m", "chat": "0b4f6a1e-3c1d-4d53-9a58-0d5f2c7e9b11"});
    let refused = takes_chat(&old.link, &args).unwrap_err();
    assert_eq!(
        format!("{refused:#}"),
        "The sandbox m runs an older Vendetta. Update it, then try again."
    );
    assert_eq!(old.sandbox.asked("create_agent")[0]["check_only"], true);
    takes_chat(&old.link, &json!({"project": "m"})).unwrap();
    // Any other refusal is its create's to say.
    let other = linked(&[("create_agent", Err("no such login".into()))]);
    running(&other);
    takes_chat(&other.link, &args).unwrap();
}
