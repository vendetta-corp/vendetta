//! Tests for the calls of a group's keeper: who makes them, whose turn they are for, and what they
//! say of it. `world::group_members` runs them on agents.

use super::*;
use std::{os::unix::fs::PermissionsExt, sync::Arc};
use vendetta_agents::agents::{
    group_members::Groups,
    owner::Owner,
    prompts::{Origin, OriginKind},
};
use vendetta_layers_testing::{BRIDGED, fixture};
use vendetta_people::people::sandboxes::projects;
use vendetta_protocol::sandbox_key;

const TURN: &str = "7c1f09ab52e6d344";
const SESSION: &str = "listed";

/// A worker's state, with one agent of each `sessions` that has exited.
struct Desk {
    directory: tempfile::TempDir,
    instance: Arc<vendetta_instance::Instance>,
}

impl Desk {
    fn new(name: &str) -> Self {
        vendetta_layers_testing::serve();
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new(name);
        for (variable, folder) in [("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
            instance.set_var(variable, directory.path().join(folder));
        }
        instance.set_var("VENDETTA_TEST_LOG_ROOM", "none");
        Self {
            directory,
            instance,
        }
    }

    /// Opens the log, and lists the conversations `sessions` in the history.
    fn begin(&self, sessions: &[&str]) {
        vendetta_agents::agents::message_log::begin();
        vendetta_agents::agents::message_log::start().unwrap();
        let entry = |session: &&str| {
            // One that keeps no transcript.
            let provider = if *session == "bare" {
                BRIDGED
            } else {
                fixture::ID
            };
            json!({
                "boot": "before", "server": "", "pane": "", "tmux_session": "p", "pid": 1,
                "process_start": "1", "provider": provider, "session_id": session, "state": "idle",
                "detail": "", "tab": "", "cwd": "/", "project": "p", "title": "Listed",
                "updated_ms": vendetta_protocol::now_ms_i64(),
            })
        };
        let entries: Vec<Value> = sessions.iter().map(entry).collect();
        std::fs::create_dir_all(history::directory()).unwrap();
        vendetta_layers_testing::write_journal(
            &history::directory().join("journal.json"),
            &json!(entries).to_string(),
        );
    }

    fn bare(&self) -> Control {
        let socket = self.directory.path().join("no-tmux");
        Control::new(vendetta_agents::terminals::terminal::open(Some(socket)).unwrap())
    }

    /// This worker itself, as its groups' keeper.
    fn keeper(&self) -> Control {
        self.bare().owner(Owner::Always)
    }

    /// The coordinator's own link.
    fn coordinator(&self) -> Control {
        self.keeper().coordinator_link(true).linked_owner(true)
    }
}

/// Has the history list `runs`, each a session and its process, the newest last.
fn record(runs: &[(&str, &str)], session_file: &str) {
    let now = vendetta_protocol::now_ms_i64();
    let entries: Vec<Value> = (0..)
        .zip(runs)
        .map(|(at, (session, start))| {
            json!({
                "boot": "before", "server": "", "pane": "", "tmux_session": "p", "pid": 1,
                "process_start": start, "provider": fixture::ID, "session_id": session,
                "state": "idle", "detail": "", "tab": "", "cwd": "/", "project": "p",
                "title": "Listed", "updated_ms": now + at, "session_file": session_file,
            })
        })
        .collect();
    vendetta_layers_testing::write_journal(
        &history::directory().join("journal.json"),
        &json!(entries).to_string(),
    );
}

/// Joins this worker to a coordinator that knows it as `id`; none for no coordinator.
fn enroll(id: Option<&str>) {
    let folder = enrollment::directory();
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("enrollment.json");
    match id {
        Some(id) => {
            let enrolled = json!({"worker_id": id, "token": "t"});
            std::fs::write(file, enrolled.to_string()).unwrap();
        }
        None => std::fs::remove_file(file).unwrap(),
    }
}

fn key(session: &str) -> String {
    vendetta_protocol::conversation_key("", fixture::ID, 0, "", session)
}

fn prompt(turn: &str) -> String {
    with_files(turn, &[])
}

fn with_files(turn: &str, files: &[&str]) -> String {
    group_prompt::write(&group_prompt::Prompt {
        harness: fixture::ID.into(),
        turn: turn.into(),
        title: "Plan".into(),
        members: vec!["API".into(), "App".into()],
        entries: vec![group_prompt::Entry {
            from: group_prompt::From::Owner,
            to_you: true,
            at: "14:05".into(),
            reply_to: None,
            attached: 0,
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            cut: false,
            text: "words".into(),
        }],
        ..group_prompt::Prompt::default()
    })
}

fn join(agent: &str, group: &str, no: u32) -> Value {
    json!({"agent": agent, "join": {"group": group, "no": no, "place": {"kind": "own"}}})
}

fn turn_of(agent: &str, group: &str, no: u32, turn: &str) -> Value {
    json!({"agent": agent, "group": group, "no": no, "turn": turn, "text": prompt(turn)})
}

fn read_of(agent: &str, group: &str, no: u32, turn: &str) -> Value {
    json!({"agent": agent, "group": group, "no": no, "turn": turn})
}

/// A file of one piece for a turn.
fn piece_of(agent: &str, group: &str, no: u32, turn: &str) -> Value {
    let mut params = read_of(agent, group, no, turn);
    params["file"] = json!({"id": "", "offset": 0, "size": 3, "data": "YWJj", "extension": "txt"});
    params
}

fn stop(control: &mut Control, agent: &str, group: &str, no: u32, turn: &str) -> StopState {
    let stopped = control.call("group_stop", read_of(agent, group, no, turn));
    let stopped: TurnStopped = serde_json::from_value(stopped.unwrap()).unwrap();
    stopped.state
}

fn refusal(control: &mut Control, method: &str, params: Value) -> String {
    let error = control.call(method, params).expect_err("refused");
    format!("{error:#}")
}

fn read(control: &mut Control, method: &str, params: Value) -> TurnRead {
    serde_json::from_value(control.call(method, params).unwrap()).unwrap()
}

/// The owner paused a declared agent: what only a person asks waits, what they ask starts it.
#[test]
fn a_paused_agent_is_started_by_no_turn_of_a_person_alone() {
    use vendetta_agents::agents::bindings;
    let desk = Desk::new("group-paused");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let agent = key(SESSION);
    let declared = json!([{"folder": "/", "id": "writer", "provider": fixture::ID, "cwd": "/",
        "conversation_key": agent, "paused": true, "spec": {}}]);
    let declared = serde_json::from_value(declared).unwrap();
    bindings::update(|store| {
        store.agents = declared;
        Ok(())
    })
    .unwrap();
    assert!(bindings::is_paused(&agent).unwrap());
    let mut keeper = desk.keeper();
    keeper.call("group_member", join(&agent, "g", 1)).unwrap();
    let mut starts = |turn: &str, unless_paused: bool| {
        let mut params = turn_of(&agent, "g", 1, turn);
        params["starts"] = true.into();
        params["unless_paused"] = unless_paused.into();
        keeper.call("group_turn", params).unwrap();
        let kept = inbox::find(turn).unwrap().unwrap().kept;
        kept.starts.is_some()
    };
    assert!(!starts(TURN, true));
    assert!(starts("0c1f09ab52e6d344", false));
}

#[test]
fn every_call_is_only_for_the_keeper_of_the_group() {
    let desk = Desk::new("group-callers");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let agent = key(SESSION);
    let calls: [_; CALLS.len()] = [
        join(&agent, "g", 1),
        turn_of(&agent, "g", 1, TURN),
        read_of(&agent, "g", 1, TURN),
        read_of(&agent, "g", 1, TURN),
        piece_of(&agent, "g", 1, TURN),
        json!({"group": "g", "no": 1}),
        json!({"groups": []}),
    ];
    let calls: Vec<_> = CALLS.into_iter().zip(calls).collect();
    let refused = |who: &str, mut control: Control| {
        for (method, params) in &calls {
            let error = refusal(&mut control, method, params.clone());
            assert!(
                error.contains("only for the keeper of the group"),
                "{who}, {method}: {error}"
            );
        }
    };
    let others = |own: &dyn Fn() -> Control| {
        let mut for_agent = own();
        for_agent.set_for_agent(true);
        refused("an agent", for_agent);
        let mut person = own();
        person.speak_for(Some(Origin::of(
            OriginKind::Unconfirmed,
            Some("ana".into()),
        )));
        refused("another person", person);
        refused("a sandbox's host", own().sandbox_link(true));
    };
    // Joined to none, it is this worker's own.
    others(&|| desk.keeper());
    refused("a coordinator it is not joined to", desk.coordinator());
    refused("without peers", desk.keeper().without_peers());
    refused("a person's share", desk.keeper().sandboxes_only());
    for (method, params) in &calls {
        desk.keeper().call(method, params.clone()).unwrap();
    }
    let joins = join(&agent, "g", 1);
    desk.keeper().call("group_member", joins).unwrap();
    // Joined, it is the coordinator's, and that knows none of what this worker kept.
    enroll(Some("one"));
    others(&|| desk.coordinator());
    refused("this worker", desk.keeper());
    let not_owners = || desk.keeper().coordinator_link(true);
    refused("a link that is not the owner's", not_owners());
    let its_own = |control: &mut Control, group: &str| {
        for (at, method) in [(1, "group_turn"), (2, "group_read")] {
            let mut params = calls[at].1.clone();
            params["group"] = group.into();
            let error = refusal(control, method, params);
            assert!(error.contains("not in the group"), "{method}: {error}");
        }
    };
    its_own(&mut desk.coordinator(), "g");
    desk.coordinator()
        .call("group_member", join(&agent, "g", 1))
        .unwrap_err();
    desk.coordinator()
        .call("group_member", join(&agent, "h", 1))
        .unwrap();
    desk.coordinator()
        .call("group_read", read_of(&agent, "h", 1, "0c1f09ab52e6d344"))
        .unwrap();
    // Nor does another coordinator, or none, of what that kept.
    enroll(Some("two"));
    its_own(&mut desk.coordinator(), "h");
    enroll(None);
    its_own(&mut desk.keeper(), "h");
    // An enrollment that can't be read is one all the same.
    enroll(Some("one"));
    std::fs::write(enrollment::directory().join("enrollment.json"), "{").unwrap();
    refused("this worker", desk.keeper());
    refused("an unknown coordinator", desk.coordinator());
}

#[test]
fn a_turn_is_its_members_alone_and_saved_once() {
    let desk = Desk::new("group-turn-saved");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION, "other"]);
    let (agent, other) = (key(SESSION), key("other"));
    let mut keeper = desk.keeper();
    keeper.call("group_member", join(&agent, "g", 1)).unwrap();
    keeper.call("group_member", join(&agent, "h", 1)).unwrap();
    keeper.call("group_member", join(&other, "g", 2)).unwrap();
    // One that is in the group already stays the member it is.
    let again = keeper.call("group_member", join(&agent, "g", 3)).unwrap();
    let again: MemberState = serde_json::from_value(again).unwrap();
    assert_eq!((again.ok, again.is, again.reason), (false, Some(1), None));
    // Another group, number or agent.
    for (agent, group, no) in [
        (&agent, "none", 1),
        (&agent, "g", 3),
        (&sandbox_key("box", &agent).unwrap(), "g", 1),
    ] {
        for method in ["group_turn", "group_read"] {
            let params = match method {
                "group_turn" => turn_of(agent, group, no, TURN),
                _ => read_of(agent, group, no, TURN),
            };
            let error = refusal(&mut keeper, method, params);
            assert!(error.contains("not in the group"), "{group} {no}: {error}");
        }
    }
    // What is not this turn's prompt.
    let texts = [
        String::new(),
        "words".into(),
        prompt("8c1f09ab52e6d344"),
        format!("{}\nmore", prompt(TURN)),
    ];
    for text in texts {
        let mut params = turn_of(&agent, "g", 1, TURN);
        params["text"] = text.into();
        let error = refusal(&mut keeper, "group_turn", params);
        assert!(error.contains("Not the prompt"), "{error}");
    }
    let mut unnamed = turn_of(&agent, "g", 1, TURN);
    unnamed["turn"] = "one".into();
    refusal(&mut keeper, "group_turn", unnamed);
    let mut files = turn_of(&agent, "g", 1, TURN);
    files["files"] = json!(["a"]);
    refusal(&mut keeper, "group_turn", files);
    assert!(inbox::unsettled().unwrap().is_empty());
    let unknown = read(&mut keeper, "group_read", read_of(&agent, "g", 1, TURN));
    assert_eq!(unknown.state, TurnState::Unknown);

    // Two calls at once.
    std::thread::scope(|scope| {
        let calls = [0, 1].map(|_| {
            scope.spawn(|| {
                let _entered = desk.instance.enter();
                let params = turn_of(&agent, "g", 1, TURN);
                read(&mut desk.keeper(), "group_turn", params).state
            })
        });
        for call in calls {
            assert_eq!(call.join().unwrap(), TurnState::Waiting);
        }
    });
    let rows = inbox::unsettled().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].is_groups() && !rows[0].kept.owners && rows[0].kept.starts.is_none());
    let waits = read(&mut keeper, "group_read", read_of(&agent, "g", 1, TURN));
    assert_eq!(waits.waits_for, Some(TurnWait::Exited));
    // Neither another member nor the same one of another group has it.
    for params in [turn_of(&other, "g", 2, TURN), turn_of(&agent, "h", 1, TURN)] {
        let error = refusal(&mut keeper, "group_turn", params);
        assert!(error.contains("not the member's"), "{error}");
    }
    assert_eq!(inbox::unsettled().unwrap().len(), 1);
}

#[test]
fn a_turn_that_never_went_says_why() {
    let desk = Desk::new("group-turn-ended");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let agent = key(SESSION);
    let mut keeper = desk.keeper();
    keeper.call("group_member", join(&agent, "g", 1)).unwrap();
    let not_started = inbox::code(InputBlockReason::NotStarted);
    let cases = [
        (State::Cancelled, None, TurnState::Cancelled, None),
        (
            State::Cancelled,
            Some(inbox::HANDED_ON),
            TurnState::Cancelled,
            Some(TurnEnd::Moved),
        ),
        (
            State::Refused,
            Some(&*not_started),
            TurnState::Refused,
            Some(TurnEnd::NotStarted),
        ),
        (State::Refused, None, TurnState::Refused, None),
        (State::MayHaveArrived, None, TurnState::MayHaveArrived, None),
    ];
    for (n, (to, why, state, end)) in cases.into_iter().enumerate() {
        let turn = format!("{n:016x}");
        read(&mut keeper, "group_turn", turn_of(&agent, "g", 1, &turn));
        if to == State::MayHaveArrived {
            let waits = inbox::find(&turn).unwrap().unwrap();
            assert!(waits.hands_on().unwrap());
        }
        let row = inbox::find(&turn).unwrap().unwrap();
        assert!(row.settle(to, why).unwrap());
        // Asked for again it stands as it does, and goes nowhere.
        for method in ["group_read", "group_turn"] {
            let params = match method {
                "group_turn" => turn_of(&agent, "g", 1, &turn),
                _ => read_of(&agent, "g", 1, &turn),
            };
            let stands = read(&mut keeper, method, params);
            assert_eq!((stands.state, stands.why), (state, end), "{turn}");
            assert_eq!(stands.closed, state != TurnState::MayHaveArrived, "{turn}");
        }
    }
}

/// It goes in a turn of its own, as its keeper wrote it: the owner may only take it back.
#[test]
fn a_waiting_turn_is_neither_changed_nor_moved_and_can_be_cancelled() {
    let desk = Desk::new("group-turn-kept");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    vendetta_agents::agents::prompts::install(Default::default());
    let agent = key(SESSION);
    let mut keeper = desk.keeper();
    keeper.call("group_member", join(&agent, "g", 1)).unwrap();
    read(&mut keeper, "group_turn", turn_of(&agent, "g", 1, TURN));
    let error = refusal(
        &mut keeper,
        "edit_prompt",
        json!({"prompt": TURN, "text": "other words"}),
    );
    assert!(
        error.contains("Only a message of the owner's can be changed"),
        "{error}"
    );
    for action in ["move", "pause", "resume", "again", "clear"] {
        let args = json!({"prompt": TURN, "action": action, "to": 0});
        let changed = keeper.call("queue_prompt", args).unwrap();
        assert_eq!(changed["edited"], false, "{action}");
    }
    let row = inbox::find(TURN).unwrap().unwrap();
    assert_eq!((row.state, row.text), (State::Waiting, prompt(TURN)));
    assert!(row.kept.group.is_some() && row.kept.after_turn.is_none());
    let taken = keeper.call("cancel_prompt", json!({"prompt": TURN}));
    assert_eq!(taken.unwrap()["cancelled"], true);
    let ended = read(&mut keeper, "group_read", read_of(&agent, "g", 1, TURN));
    assert_eq!((ended.state, ended.closed), (TurnState::Cancelled, true));
}

#[test]
fn a_member_works_in_its_groups_place_alone() {
    let desk = Desk::new("group-place");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION, "bare"]);
    let state = vendetta_protocol_rt::state_directory();
    let made = |origin: &str, created_ms: i64| {
        let entry = json!({"repo": "/r", "origin": origin, "created_ms": created_ms});
        projects::update(&state, |projects| {
            projects.insert("box".into(), serde_json::from_value(entry)?);
            Ok(())
        })
        .unwrap();
    };
    let mut keeper = desk.keeper();
    let mut asks = |agent: &str, place: Option<Value>| -> MemberState {
        let join = place.map(|place| json!({"group": "g", "no": 1, "place": place}));
        let params = match join {
            Some(join) => json!({"agent": agent, "join": join}),
            None => json!({"agent": agent}),
        };
        serde_json::from_value(keeper.call("group_member", params).unwrap()).unwrap()
    };
    let agent = key(SESSION);
    let boxed = sandbox_key("box", &agent).unwrap();
    let in_box = |created_ms: i64| Place::Sandbox {
        name: "box".into(),
        created_ms,
    };
    assert_eq!(asks(&boxed, None).reason, Some(NoMember::Gone));
    made("attached", 7);
    assert_eq!(asks(&boxed, None).reason, Some(NoMember::Place));
    made("new", 7);
    // The place is this worker's word, and another is refused whatever is asked for.
    for (agent, place, is) in [
        (&boxed, json!({"kind": "own"}), in_box(7)),
        (&boxed, json!(in_box(6)), in_box(7)),
        (&agent, json!(in_box(7)), Place::Own {}),
    ] {
        let refused = asks(agent, Some(place));
        assert_eq!((refused.ok, refused.reason), (false, Some(NoMember::Place)));
        assert_eq!(refused.place, Some(is));
    }
    let shared = vendetta_protocol::peer_key("ana", &agent).unwrap();
    assert_eq!(asks(&shared, None).reason, Some(NoMember::Shared));
    assert_eq!(asks(&key("none"), None).reason, Some(NoMember::Gone));
    let bare = vendetta_protocol::conversation_key("", BRIDGED, 0, "", "bare");
    assert_eq!(asks(&bare, None).reason, Some(NoMember::NoTranscripts));
    assert!(group_members::checked().unwrap().members.is_empty());
    // To ask joins nothing; to join does, with what the keeper shows of it.
    assert!(asks(&agent, None).ok);
    assert!(group_members::checked().unwrap().members.is_empty());
    let joined = asks(&agent, Some(json!({"kind": "own"})));
    assert_eq!((joined.ok, &*joined.harness), (true, fixture::ID));
    assert_eq!(joined.conversation, agent);
    assert_eq!(joined.place, Some(Place::Own {}));

    // A sandbox removed, or made anew under its name, is no place of the group any more.
    let member = Membership {
        group: "s".into(),
        no: 1,
        keeper: None,
        place: in_box(7),
        conversation: boxed.clone(),
        process: String::new(),
        stopped: None,
    };
    group_members::update(|groups| groups.join(member)).unwrap();
    let is_in = |control: &Control| control.member("group_read", &boxed, "s", 1);
    is_in(&keeper).unwrap();
    made("new", 8);
    let anew = is_in(&keeper).unwrap_err().to_string();
    assert!(anew.starts_with("group_place"), "{anew}");
    projects::update(&state, |projects| {
        projects.clear();
        Ok(())
    })
    .unwrap();
    let gone = is_in(&keeper).unwrap_err().to_string();
    assert!(gone.starts_with("group_place"), "{gone}");
}

#[test]
fn what_can_not_be_read_or_saved_is_refused_and_nothing_is_lost() {
    let desk = Desk::new("group-storage");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let agent = key(SESSION);
    let mut keeper = desk.keeper();
    keeper.call("group_member", join(&agent, "g", 1)).unwrap();
    let members = vendetta_protocol_rt::state_directory().join("group-members.json");
    let saved = std::fs::read(&members).unwrap();
    std::fs::write(&members, "{").unwrap();
    refusal(&mut keeper, "group_turn", turn_of(&agent, "g", 1, TURN));
    refusal(&mut keeper, "group_read", read_of(&agent, "g", 1, TURN));
    refusal(&mut keeper, "group_member", join(&agent, "g", 2));
    assert_eq!(std::fs::read(&members).unwrap(), b"{");
    std::fs::write(&members, saved).unwrap();
    let unknown = read(&mut keeper, "group_read", read_of(&agent, "g", 1, TURN));
    assert_eq!(unknown.state, TurnState::Unknown);

    // A log that a full disk keeps from the worker: neither taken nor unknown.
    inbox::closed(&inbox::Error::DiskFull);
    for (method, params) in [
        ("group_turn", turn_of(&agent, "g", 1, TURN)),
        ("group_read", read_of(&agent, "g", 1, TURN)),
    ] {
        refusal(&mut keeper, method, params);
    }
    assert_eq!(
        group_members::checked().unwrap().members.len(),
        1,
        "still a member"
    );
}

#[test]
fn an_agent_waits_for_what_its_listing_says() {
    let of = |agent: Value| {
        let standing = Standing::of(&agent);
        (standing.rests, standing.waits_for, standing.resets_ms)
    };
    let waits = |what| (false, Some(what), None);
    let rests = (true, None, None);
    assert_eq!(of(json!({"state": "idle"})), rests);
    assert_eq!(of(json!({"state": "input"})), rests);
    let background = json!({"state": "running", "background": {"jobs": 1}});
    assert_eq!(of(background), rests);
    assert_eq!(of(json!({"state": "running"})), waits(TurnWait::Working));
    let compacts = json!({"state": "idle", "compacting_ms": 5});
    assert_eq!(of(compacts), waits(TurnWait::Working));
    assert_eq!(of(json!({"state": "approval"})), waits(TurnWait::Approval));
    let asks = json!({"state": "input", "question_pending": true});
    assert_eq!(of(asks), waits(TurnWait::Question));
    let limited = json!({"state": "limited", "limit_resets_ms": 9});
    assert_eq!(of(limited), (false, Some(TurnWait::Limit), Some(9)));
    assert_eq!(of(json!({"state": "unknown"})), waits(TurnWait::NoInput));
    assert_eq!(of(json!({})), waits(TurnWait::NoInput));
    // A mode nobody knows is not known to ask the owner first.
    assert!(asks_in("default") && !asks_in("bypassPermissions") && !super::asks(None));
}

fn asks_in(mode: &str) -> bool {
    asks(Some(mode))
}

/// How a turn stands that its agent has read, with `came` of it.
fn stands(came: turns::Came, standing: Option<Standing>, went_on: bool) -> TurnRead {
    let desk = Desk::new("group-came");
    let _entered = desk.instance.enter();
    let mut read = TurnRead {
        state: TurnState::Unknown,
        why: None,
        waits_for: None,
        resets_ms: None,
        conversation: key(SESSION),
        replies: Vec::new(),
        more: false,
        own_chat: false,
        closed: false,
    };
    let found = Turn {
        conversation: Some(key(SESSION)),
        state: State::Read,
        why: None,
        of: None,
        unnamed: false,
        begun: true,
        came,
    };
    came_of(&mut read, TURN, &found, standing, went_on, SESSION);
    read
}

#[test]
fn a_turn_runs_until_its_transcript_was_read_or_another_message_came() {
    let resting = || {
        Some(Standing {
            rests: true,
            ..Standing::default()
        })
    };
    let waiting = |waits_for| {
        Some(Standing {
            waits_for: Some(waits_for),
            resets_ms: Some(9),
            ..Standing::default()
        })
    };
    let came = |end, replied, next| turns::Came {
        end,
        replied,
        next,
        own_chat: next && !replied && end.is_none(),
        ..turns::Came::default()
    };
    let is = |read: &TurnRead| (read.state, read.waits_for, read.closed);
    let runs = |waits_for| (TurnState::Running, waits_for, false);
    let nothing = || came(None, false, false);

    // What its transcript may still say is not read yet, whether it rests, replied or is gone.
    assert_eq!(is(&stands(nothing(), resting(), false)), runs(None));
    assert_eq!(
        is(&stands(came(None, true, false), resting(), false)),
        runs(None)
    );
    assert_eq!(is(&stands(nothing(), None, false)), runs(None));
    assert_eq!(is(&stands(nothing(), None, true)), runs(None));
    for (waits, says) in [
        (TurnWait::Working, None),
        (TurnWait::Question, Some(TurnWait::Question)),
        (TurnWait::Approval, Some(TurnWait::Approval)),
        (TurnWait::NoInput, None),
    ] {
        assert_eq!(is(&stands(nothing(), waiting(waits), false)), runs(says));
    }
    // An error where it waits for its limit is no end: it goes on after that.
    let error = came(Some(TurnEnd::Error), false, false);
    let limited = stands(error, waiting(TurnWait::Limit), false);
    assert_eq!(is(&limited), runs(Some(TurnWait::Limit)));
    assert_eq!((limited.why, limited.resets_ms), (None, Some(9)));

    // The next message ends it, whatever its agent does.
    let over = (TurnState::Over, None, true);
    let own = stands(came(None, false, true), waiting(TurnWait::Working), false);
    assert_eq!((is(&own), own.own_chat, own.why), (over, true, None));
    let replied = stands(came(None, true, true), waiting(TurnWait::Question), false);
    assert_eq!((is(&replied), replied.own_chat), (over, false));
    let interrupted = came(Some(TurnEnd::Interrupted), false, true);
    let interrupted = stands(interrupted, resting(), false);
    assert_eq!(is(&interrupted), over);
    assert_eq!(interrupted.why, Some(TurnEnd::Interrupted));
}

#[test]
fn another_keepers_name_takes_no_membership_over() {
    let desk = Desk::new("group-keepers-name");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let agent = key(SESSION);
    enroll(Some("one"));
    desk.coordinator()
        .call("group_member", join(&agent, "g", 1))
        .unwrap();
    let before: Groups = (*group_members::checked().unwrap()).clone();
    assert_eq!(before.members[0].keeper.as_deref(), Some("one"));
    enroll(Some("two"));
    let error = refusal(
        &mut desk.coordinator(),
        "group_member",
        join(&agent, "g", 1),
    );
    assert!(error.contains("kept elsewhere"), "{error}");
    assert_eq!(*group_members::checked().unwrap(), before);
}

#[test]
fn a_stopped_turn_is_never_given_whenever_it_comes() {
    let desk = Desk::new("group-stop");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION, "other"]);
    let (agent, other) = (key(SESSION), key("other"));
    let mut keeper = desk.keeper();
    keeper.call("group_member", join(&agent, "g", 1)).unwrap();
    keeper.call("group_member", join(&other, "g", 2)).unwrap();
    // Before it came: on the disk, so that a restart knows it too.
    assert_eq!(
        stop(&mut keeper, &agent, "g", 1, TURN),
        StopState::Cancelled
    );
    let row = inbox::find(TURN).unwrap().unwrap();
    assert_eq!((row.state, &*row.text), (State::Cancelled, ""));
    let late = read(&mut keeper, "group_turn", turn_of(&agent, "g", 1, TURN));
    assert_eq!((late.state, late.closed), (TurnState::Cancelled, true));
    assert!(inbox::unsettled().unwrap().is_empty());
    // While it waits, and again.
    let waits = "8c1f09ab52e6d344";
    read(&mut keeper, "group_turn", turn_of(&agent, "g", 1, waits));
    let params = read_of(&other, "g", 2, waits);
    let error = refusal(&mut keeper, "group_stop", params);
    assert!(error.contains("not the member's"), "{error}");
    for _ in 0..2 {
        let stopped = stop(&mut keeper, &agent, "g", 1, waits);
        assert_eq!(stopped, StopState::Cancelled);
    }
    // One that was refused went nowhere either; one that may have gone was given.
    for (turn, to, is) in [
        ("9c1f09ab52e6d344", State::Refused, StopState::Cancelled),
        ("ac1f09ab52e6d344", State::MayHaveArrived, StopState::Given),
        ("bc1f09ab52e6d344", State::Given, StopState::Given),
    ] {
        read(&mut keeper, "group_turn", turn_of(&agent, "g", 1, turn));
        let row = || inbox::find(turn).unwrap().unwrap();
        if to != State::Refused {
            assert!(row().hands_on().unwrap());
        }
        if row().state != to {
            assert!(row().settle(to, None).unwrap());
        }
        assert_eq!(stop(&mut keeper, &agent, "g", 1, turn), is, "{to:?}");
        assert_eq!(row().state, to);
    }
}

#[test]
fn a_turn_goes_with_its_files_or_not_at_all() {
    let desk = Desk::new("group-files");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let agent = key(SESSION);
    let mut keeper = desk.keeper();
    keeper.call("group_member", join(&agent, "g", 1)).unwrap();
    let staged = keeper.call("group_file", piece_of(&agent, "g", 1, TURN));
    let path = staged.unwrap()["path"].as_str().unwrap().to_owned();
    assert_eq!(std::fs::read(&path).unwrap(), b"abc");
    // A second piece is taken for the same turn alone.
    let mut half = piece_of(&agent, "g", 1, TURN);
    half["file"]["size"] = 6.into();
    let begun = keeper.call("group_file", half.clone()).unwrap();
    half["file"]["upload"] = begun["upload"].clone();
    half["file"]["offset"] = 3.into();
    half["turn"] = "8c1f09ab52e6d344".into();
    let error = refusal(&mut keeper, "group_file", half);
    assert!(error.contains("for another file"), "{error}");

    let mut unnamed = turn_of(&agent, "g", 1, TURN);
    unnamed["files"] = json!([path]);
    let error = refusal(&mut keeper, "group_turn", unnamed);
    assert!(error.contains("does not name its files"), "{error}");
    let mut named = turn_of(&agent, "g", 1, TURN);
    named["text"] = with_files(TURN, &[&path]).into();
    named["files"] = json!([path]);
    let gone = format!("{path}.gone");
    let mut lacks = named.clone();
    lacks["text"] = with_files(TURN, &[&gone]).into();
    lacks["files"] = json!([gone]);
    let error = refusal(&mut keeper, "group_turn", lacks);
    assert!(error.contains("stage them again"), "{error}");
    assert!(inbox::unsettled().unwrap().is_empty());
    let waits = read(&mut keeper, "group_turn", named.clone());
    assert_eq!(waits.state, TurnState::Waiting);
    let row = inbox::find(TURN).unwrap().unwrap();
    let [file] = &row.kept.files[..] else {
        panic!("{:?}", row.kept.files)
    };
    // Named for its member, whose harness then lets it read the file.
    let prefix = vendetta_protocol_rt::agent_files_prefix(fixture::ID, SESSION);
    assert!(file.contains(&format!("/{prefix}turn-")), "{file}");
    assert!(row.text.contains(&**file) && !row.text.contains(&path));
    assert!(std::path::Path::new(file).exists());
    // Asked for again it is the same turn, its file there or not.
    stop(&mut keeper, &agent, "g", 1, TURN);
    assert!(!std::path::Path::new(file).exists());
    let again = read(&mut keeper, "group_turn", named);
    assert_eq!(again.state, TurnState::Cancelled);
}

#[test]
fn leaving_ends_a_membership_and_what_waits_for_it() {
    let desk = Desk::new("group-leave");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION, "other"]);
    let (agent, other) = (key(SESSION), key("other"));
    let mut keeper = desk.keeper();
    let state = |turn: &str| inbox::find(turn).unwrap().unwrap().state;
    let turns = ["8c1f09ab52e6d344", "9c1f09ab52e6d344", "ac1f09ab52e6d344"];
    let begin = |keeper: &mut Control| {
        for (at, (agent, group, no)) in [(&agent, "g", 1), (&other, "g", 2), (&agent, "h", 1)]
            .into_iter()
            .enumerate()
        {
            keeper.call("group_member", join(agent, group, no)).unwrap();
            let turn = turns[at];
            read(keeper, "group_turn", turn_of(agent, group, no, turn));
        }
    };
    begin(&mut keeper);
    let leave = json!({"group": "g", "no": 1});
    for _ in 0..2 {
        keeper.call("group_leave", leave.clone()).unwrap();
    }
    assert_eq!(state(turns[0]), State::Cancelled);
    assert_eq!(state(turns[1]), State::Waiting);
    let of_left = read_of(&agent, "g", 1, turns[0]);
    let error = refusal(&mut keeper, "group_read", of_left);
    assert!(error.contains("not in the group"), "{error}");
    // Another keeper's stays, and is no refusal.
    enroll(Some("one"));
    let mut coordinator = desk.coordinator();
    let others = json!({"group": "g", "no": 2});
    coordinator.call("group_leave", others).unwrap();
    coordinator
        .call("group_kept", json!({"groups": []}))
        .unwrap();
    enroll(None);
    assert_eq!(state(turns[1]), State::Waiting);
    // A list that is none is no empty one.
    for none in [json!({}), json!({"groups": null}), json!({"error": "x"})] {
        refusal(&mut keeper, "group_kept", none);
    }
    assert_eq!(group_members::checked().unwrap().members.len(), 2);
    keeper.call("group_kept", json!({"groups": ["h"]})).unwrap();
    assert_eq!(state(turns[1]), State::Cancelled);
    assert_eq!(state(turns[2]), State::Waiting);
    let left = group_members::checked().unwrap();
    assert_eq!(left.members.len(), 1);
    assert_eq!(left.members[0].group, "h");
}

#[test]
fn memberships_go_to_another_keeper_and_end_with_it() {
    let desk = Desk::new("group-keeper-changes");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let agent = key(SESSION);
    let (group, mut keeper) = ("00000000000000aa", desk.keeper());
    keeper.call("group_member", join(&agent, group, 1)).unwrap();
    read(&mut keeper, "group_turn", turn_of(&agent, group, 1, TURN));
    let asks = |mut keeper: Control| {
        let read = keeper.call("group_read", read_of(&agent, group, 1, TURN));
        read.map(|read| read["state"] == "waiting")
            .unwrap_or_default()
    };
    let follow = vendetta_agents::agents::group_keeper::follow_keeper;
    let file = vendetta_protocol_rt::state_directory().join(format!("groups/{group}.json"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{}").unwrap();
    for left in [false, true] {
        enroll(Some("one"));
        follow();
        assert!(!asks(desk.coordinator()));
        for _ in 0..2 {
            group_members::change_keeper(group, Some("one")).unwrap();
            assert!(asks(desk.coordinator()));
        }
        if left {
            std::fs::remove_file(&file).unwrap();
        }
        enroll(None);
        follow();
        // While its file is here the group is this worker's again.
        assert_eq!(asks(desk.keeper()), !left);
    }
    assert!(group_members::checked().unwrap().members.is_empty());
    let row = inbox::find(TURN).unwrap().unwrap();
    assert_eq!(row.state, State::Cancelled);
}

#[test]
fn a_list_ends_no_membership_of_a_group_that_is_still_on_its_way() {
    let desk = Desk::new("group-on-its-way");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let (group, worker) = ("00000000000000aa", "00000000000000b1");
    let mut keeper = desk.keeper();
    keeper
        .call("group_member", join(&key(SESSION), group, 1))
        .unwrap();
    enroll(Some(worker));
    group_members::change_keeper(group, Some(worker)).unwrap();
    let folder = vendetta_protocol_rt::state_directory().join("groups");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join(format!("{group}.json"));
    let noted = folder.join(format!("{group}.{worker}.over"));
    std::fs::write(&file, "{}").unwrap();
    let mut coordinator = desk.coordinator();
    let members = || group_members::checked().unwrap().members.len();
    let none = json!({"groups": []});
    coordinator.call("group_kept", none.clone()).unwrap();
    assert_eq!(members(), 1);
    // Handed over, it may have been taken after the list was made: that is asked for anew.
    std::fs::rename(&file, &noted).unwrap();
    let error = refusal(&mut coordinator, "group_kept", none.clone());
    assert!(error.starts_with("group_failed:"), "{error}");
    assert_eq!(members(), 1);
    let listed = json!({"groups": [group]});
    coordinator.call("group_kept", listed).unwrap();
    assert_eq!(members(), 1);
    std::fs::remove_file(&noted).unwrap();
    coordinator.call("group_kept", none).unwrap();
    assert_eq!(members(), 0);
}

#[test]
fn nothing_of_a_group_is_given_or_joined_while_groups_are_off() {
    let desk = Desk::new("group-off");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let (agent, mut keeper) = (key(SESSION), desk.keeper());
    keeper.call("group_member", join(&agent, "g", 1)).unwrap();
    read(&mut keeper, "group_turn", turn_of(&agent, "g", 1, TURN));
    let given = || inbox::find(TURN).unwrap().unwrap().is_its_members();
    assert!(given());
    group_members::switch(false);
    assert!(!given());
    for (method, params) in [
        ("group_member", json!({ "agent": agent })),
        ("group_turn", turn_of(&agent, "g", 1, "7c1f09ab52e6d345")),
    ] {
        let refused = refusal(&mut keeper, method, params);
        assert!(refused.starts_with("group_off:"), "{refused}");
    }
    // It waits as it did, for when they are on again.
    let still = read(&mut keeper, "group_read", read_of(&agent, "g", 1, TURN));
    assert_eq!(still.state, TurnState::Waiting);
    group_members::switch(true);
    assert!(given());
}

#[test]
fn a_join_asked_again_after_a_clear_answers_the_conversation_the_member_has_now() {
    let desk = Desk::new("group-join-clear");
    let _entered = desk.instance.enter();
    desk.begin(&[]);
    record(&[("one", "1")], "");
    let mut keeper = desk.keeper();
    let joined = |keeper: &mut Control, session: &str| {
        let joined = keeper.call("group_member", join(&key(session), "g", 1));
        let joined: MemberState = serde_json::from_value(joined.unwrap()).unwrap();
        assert!(joined.ok, "{joined:?}");
        joined.conversation
    };
    assert_eq!(joined(&mut keeper, "one"), key("one"));
    record(&[("one", "1"), ("two", "1")], "");
    group_members::update(|groups| {
        groups.members[0].conversation = key("two");
        Ok(())
    })
    .unwrap();
    assert_eq!(joined(&mut keeper, "one"), key("two"));
    // It went on elsewhere, and came back as another.
    record(&[("one", "1"), ("two", "1"), ("three", "2")], "");
    assert_eq!(joined(&mut keeper, "three"), key("three"));
    let groups = group_members::checked().unwrap();
    assert_eq!(groups.members.len(), 1);
    assert_eq!(groups.members[0].conversation, key("three"));
}

#[test]
fn a_turn_is_unknown_only_once_the_whole_transcript_was_read() {
    let desk = Desk::new("group-whole");
    let _entered = desk.instance.enter();
    desk.begin(&[SESSION]);
    let agent = key(SESSION);
    let mut keeper = desk.keeper();
    keeper.call("group_member", join(&agent, "g", 1)).unwrap();
    // Taken back here before its chat went where it may have been given.
    let moved = "8c1f09ab52e6d344";
    read(&mut keeper, "group_turn", turn_of(&agent, "g", 1, moved));
    let row = inbox::find(moved).unwrap().unwrap();
    assert!(row.settle(State::Cancelled, Some("moved")).unwrap());
    let waits = "9c1f09ab52e6d344";
    read(&mut keeper, "group_turn", turn_of(&agent, "g", 1, waits));

    // It can't be read yet.
    let transcript = desk.directory.path().join("listed.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    std::fs::set_permissions(&transcript, std::fs::Permissions::from_mode(0o000)).unwrap();
    record(&[(SESSION, "1")], transcript.to_str().unwrap());
    for (method, turn) in [
        ("group_turn", TURN),
        ("group_read", TURN),
        ("group_stop", TURN),
        ("group_read", moved),
    ] {
        let params = match method {
            "group_turn" => turn_of(&agent, "g", 1, turn),
            _ => read_of(&agent, "g", 1, turn),
        };
        let error = refusal(&mut keeper, method, params);
        assert!(error.contains("group_log"), "{method}: {error}");
    }
    assert!(inbox::find(TURN).unwrap().is_none(), "nothing was saved");
    // What waits here is known.
    let known = read(&mut keeper, "group_read", read_of(&agent, "g", 1, waits));
    assert_eq!(known.state, TurnState::Waiting);
    record(&[(SESSION, "1")], "");
    let gone = read(&mut keeper, "group_read", read_of(&agent, "g", 1, moved));
    assert_eq!(
        (gone.state, gone.why),
        (TurnState::Cancelled, Some(TurnEnd::Moved))
    );
}
