//! The host's link against a scripted sandbox in this process: a socket pair
//! for the reporter's pipe, the far end answering as a sandbox's worker would.

use super::*;
use std::{
    collections::{BTreeMap, VecDeque},
    io::Write,
    os::unix::net::UnixStream,
};
use vendetta_protocol::rpc::activity::{ActivityEntry, ActivityKind};

pub(super) type Answer = std::result::Result<Value, String>;

/// An answer that waits for [`Sandboxed::release`].
const HELD: &str = "held";

/// What the far end does with its next request of a method.
#[derive(Clone, Debug)]
pub(super) enum Next {
    /// The link ends and the request is lost with it.
    CutUnread,
    /// The request runs, and the link ends before its answer.
    CutRun,
    /// The request is never answered, and its link stays.
    Unanswered,
    Answer(Answer),
}

/// The far end of a link: says hello, answers each request from `next`, else
/// from `answers` (else `{}`; an unknown method `hold` never), each op ok, and
/// keeps what it was asked. A request ID runs once, as its worker's ledger has
/// it: asked again it gives the same answer.
pub(super) struct Sandboxed {
    up: Mutex<UnixStream>,
    asked: Mutex<Vec<(String, Value)>>,
    answers: Mutex<HashMap<String, Answer>>,
    next: Mutex<HashMap<String, VecDeque<Next>>>,
    /// Each request ID that ran, and its answer.
    pub(super) ran: Mutex<Vec<(String, Answer)>>,
    pub(super) copied: Mutex<BTreeMap<String, String>>,
    /// The connection and id of each request answered [`HELD`], by method.
    held: Mutex<Vec<(String, u32, u64)>>,
}

impl Sandboxed {
    /// Ends its link, as its reporter's death does.
    pub(super) fn cut(&self) {
        let up = self.up.lock().unwrap();
        let _ = up.shutdown(std::net::Shutdown::Both);
    }

    /// What it does with the next requests of `method`, in order.
    pub(super) fn next(&self, method: &str, next: &[Next]) {
        let mut all = self.next.lock().unwrap();
        all.entry(method.into()).or_default().extend(next.to_vec());
    }

    /// Whether its next request of `method` is left unanswered.
    fn leaves(&self, method: &str) -> bool {
        let mut next = self.next.lock().unwrap();
        let next = next.get_mut(method);
        next.is_some_and(|next| {
            next.pop_front_if(|next| matches!(next, Next::Unanswered))
                .is_some()
        })
    }

    /// Its answer to one request; none when the link ends instead.
    fn run(&self, method: &str, params: &Value) -> Option<Answer> {
        let next = {
            let mut next = self.next.lock().unwrap();
            next.get_mut(method).and_then(VecDeque::pop_front)
        };
        if matches!(next, Some(Next::CutUnread)) {
            return None;
        }
        let id = params["request_id"].as_str();
        let mut ran = self.ran.lock().unwrap();
        let known = id.and_then(|id| ran.iter().find(|(ran, _)| ran == id));
        let answer = match (&next, known) {
            (Some(Next::Answer(answer)), _) => return Some(answer.clone()),
            (_, Some((_, answer))) => answer.clone(),
            (_, None) => {
                let answer = self.answers.lock().unwrap().get(method).cloned();
                let answer = answer.unwrap_or_else(|| Ok(json!({})));
                if let Some(id) = id {
                    ran.push((id.to_owned(), answer.clone()));
                }
                answer
            }
        };
        (!matches!(next, Some(Next::CutRun))).then_some(answer)
    }

    fn line(&self, line: &Up) {
        let mut bytes = line.to_vec().unwrap();
        bytes.push(b'\n');
        let _ = self.up.lock().unwrap().write_all(&bytes);
    }

    fn frame(&self, c: u32, frame: &Frame) {
        let frame = serde_json::value::to_raw_value(frame).unwrap();
        self.line(&Up::Frame { c, frame });
    }

    pub(super) fn event(&self, event: Event) {
        self.frame(EVENTS, &Frame::Event { seq: 1, event });
    }

    pub(super) fn answer(&self, method: &str, answer: Answer) {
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

    /// The methods it was asked, in order.
    pub(super) fn methods(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        asked.iter().map(|(method, _)| method.clone()).collect()
    }

    pub(super) fn asked(&self, method: &str) -> Vec<Value> {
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
                    let asked = (method.clone(), params.clone());
                    self.asked.lock().unwrap().push(asked);
                    if method == "hold" || self.leaves(&method) {
                        continue;
                    }
                    let answers = self.answers.lock().unwrap();
                    if answers.get(&method) == Some(&Err(HELD.into())) {
                        self.held.lock().unwrap().push((method, c, id));
                        continue;
                    }
                    drop(answers);
                    let Some(answer) = self.run(&method, &params) else {
                        return self.cut();
                    };
                    let (result, error) = match answer {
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

pub(super) struct Linked {
    pub(super) sandbox: Arc<Sandboxed>,
    pub(super) link: Arc<Link>,
    pub(super) links: Arc<Links>,
    published: Arc<Mutex<Vec<Event>>>,
    reading: thread::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

/// Sandbox `m` linked through a scripted far end, whose answers are set
/// before its hello.
pub(super) fn linked(answers: &[(&str, Answer)]) -> Linked {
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
        asked: Mutex::default(),
        publish: Box::new({
            let published = published.clone();
            move |event| published.lock().unwrap().push(event.clone())
        }),
        config: None,
    });
    let link = Arc::new(Link::new(sandbox));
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
        up: Mutex::new(UnixStream::pair().unwrap().0),
        asked: Mutex::default(),
        answers: Mutex::new(answers),
        next: Mutex::default(),
        ran: Mutex::default(),
        copied: Mutex::default(),
        held: Mutex::default(),
    });
    let reading = join(&link, &links, &scripted);
    links.put(&link);
    Linked {
        sandbox: scripted,
        link,
        links,
        published,
        reading,
        _dir: dir,
    }
}

/// A new link to `scripted`: its hello said, and read by the host.
fn join(link: &Arc<Link>, links: &Arc<Links>, scripted: &Arc<Sandboxed>) -> thread::JoinHandle<()> {
    let (near, far) = UnixStream::pair().unwrap();
    *scripted.up.lock().unwrap() = far.try_clone().unwrap();
    {
        let scripted = scripted.clone();
        vendetta_instance::spawn(move || scripted.serve(far));
    }
    scripted.line(&Up::Other(FromSandbox::Hello(Hello {
        protocol: LINK_PROTOCOL,
        version: "1".into(),
        sandbox: "m".into(),
        providers: vec!["claude".into()],
        copied: scripted.copied.lock().unwrap().clone(),
    })));
    let (conn, reading) = open(
        Carrier::Stream(near.try_clone().unwrap()),
        near.try_clone().unwrap(),
        Box::new(near),
    );
    *link.conn.lock().unwrap() = Some(conn.clone());
    let (link, links) = (link.clone(), links.clone());
    vendetta_instance::spawn(move || read(link, links, conn, reading))
}

impl Links {
    fn put(&self, link: &Arc<Link>) {
        let name = link.sandbox.name.clone();
        self.links.lock().unwrap().insert(name, link.clone());
    }
}

impl Linked {
    /// [`Links::command`] to it.
    pub(super) fn command(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.links.command("m", method, params, timeout)
    }

    /// Links it anew, as the supervisor does when its settings changed.
    pub(super) fn settle_anew(&self) {
        let mut sandbox = self.link.sandbox.clone();
        sandbox.memory = "3g".into();
        self.link.drop_conn();
        let link = Arc::new(Link::new(sandbox));
        self.links.put(&link);
        join(&link, &self.links, &self.sandbox);
    }

    /// Lets go of it, as the supervisor does once it is removed.
    pub(super) fn remove(&self) {
        self.links.links.lock().unwrap().clear();
        self.link.drop_conn();
    }

    /// Links again each time its link ended, as the supervisor does, until
    /// what it returns is dropped.
    pub(super) fn relinking(&self) -> Relinking {
        self.relinking_after(Duration::from_millis(5))
    }

    /// [`Self::relinking`], a link made `after` the last one ended.
    pub(super) fn relinking_after(&self, after: Duration) -> Relinking {
        let go = Arc::new(AtomicBool::new(true));
        let (link, links, sandbox) = (self.link.clone(), self.links.clone(), self.sandbox.clone());
        let going = go.clone();
        vendetta_instance::spawn(move || {
            while going.load(Ordering::Acquire) {
                let ended = link
                    .conn
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_none_or(|conn| conn.closed.load(Ordering::Acquire));
                thread::sleep(after);
                if ended {
                    join(&link, &links, &sandbox);
                }
            }
        });
        Relinking(go)
    }

    /// The host's state of it, as its supervisor reads it.
    pub(super) fn state(&self, state: SandboxState) {
        self.link.set(
            &self.links,
            Known {
                state: Some(state),
                error: None,
                image: String::new(),
            },
        );
    }

    pub(super) fn serve_host_call(&self, call: u64) {
        super::host_calls::serve_host_call(&self.link, &self.links, call);
    }
}

pub(super) struct Relinking(Arc<AtomicBool>);

impl Drop for Relinking {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(super) fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(20));
    }
}

pub(super) fn running(linked: &Linked) {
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
    linked.sandbox.cut();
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

/// The take and the answer are each asked again over the next link, under the
/// same request ID, and the command they are about runs here once.
#[test]
fn a_sandboxs_command_for_the_host_survives_a_cut_before_its_take_and_before_its_answer() {
    for (take, reply) in [
        (Next::CutUnread, Next::CutUnread),
        (Next::CutRun, Next::CutUnread),
        (Next::CutUnread, Next::CutRun),
        (Next::CutRun, Next::CutRun),
    ] {
        // No agent asks for it, and its refusal is an answer too.
        let payload = json!({"secret": "none"});
        let linked = linked(&[("host_take", Ok(payload))]);
        running(&linked);
        let _relinking = linked.relinking();
        linked.sandbox.next("host_take", &[take]);
        linked.sandbox.next("host_reply", &[reply]);
        linked.serve_host_call(7);
        let takes = linked.sandbox.asked("host_take");
        assert_eq!(takes.len(), 2, "{takes:?}");
        assert_eq!(takes[0], takes[1]);
        assert!(takes[0]["request_id"].is_string(), "{takes:?}");
        let replies = linked.sandbox.asked("host_reply");
        assert_eq!(replies.len(), 2, "{replies:?}");
        assert_eq!(replies[0], replies[1]);
        assert!(replies[0]["error"].is_string(), "{replies:?}");
    }
}

/// A call's announcement, and a new link's look at the held ones, both name it.
#[test]
fn a_host_call_named_twice_is_taken_once() {
    let linked = linked(&[("host_take", Err("host_gone: that call was taken".into()))]);
    running(&linked);
    // Its take, by whichever names it first, waits for a link while the call
    // is named again and again.
    linked.sandbox.next("host_take", &[Next::CutUnread]);
    linked
        .sandbox
        .answer("host_calls", Ok(json!({"calls": [7]})));
    linked.sandbox.event(Event::HostCall { call: 7 });
    wait("the take", || !linked.sandbox.asked("host_take").is_empty());
    for _ in 0..5 {
        linked.serve_host_call(7);
    }
    assert_eq!(linked.sandbox.asked("host_take").len(), 1);
    let _relinking = linked.relinking();
    wait("the take again", || {
        linked.sandbox.asked("host_take").len() >= 2
    });
    let takes = linked.sandbox.asked("host_take");
    assert_eq!(takes[0], takes[1]);
}
