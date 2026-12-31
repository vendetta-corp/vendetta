//! A group's members on a running worker that keeps the group itself (docs/protocol.md, "Group
//! members"): a turn is given once and to an agent at rest, quiet in its own chat, and what came of
//! it is read back, over a restart of the worker too.

use super::{
    team_relay::{SOON, Team},
    worker::Worker,
    *,
};
use anyhow::Result;
use vendetta_agents::agents::{
    group_members, handle,
    message_log::{
        self,
        inbox::{self, State},
    },
};
use vendetta_protocol::{
    group_prompt,
    prompt_lines::Own,
    rpc::{Request, groups::*},
};

/// Calls `request` as the keeper in `worker`'s own process does.
fn try_ask<R: Request>(worker: &Worker, request: &R) -> Result<R::Reply> {
    worker.run(|| {
        let socket = Some(worker.dir.join("tmux.sock"));
        let terminals = vendetta_agents::terminals::terminal::open(socket)?;
        let mut control = handle::open(terminals, handle::Open::default());
        handle::request(&mut *control, request)
    })
}

/// What a call says while the log is behind the chat. Any other error is its answer.
const NOT_READ: [&str; 2] = [
    "group_log: ",
    "The log has not read what this agent was told last",
];

/// What came of `request` once the log has read the chat: asked again until then, as the keeper does.
fn once_read<R: Request>(worker: &Worker, request: &R) -> Result<R::Reply, String> {
    let started = std::time::Instant::now();
    loop {
        let came = try_ask(worker, request).map_err(|error| format!("{error:#}"));
        let behind = |error: &String| NOT_READ.iter().any(|said| error.contains(said));
        let reads = came.as_ref().is_err_and(behind);
        if !reads || started.elapsed() > std::time::Duration::from_secs(15) {
            return came;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn ask<R: Request>(worker: &Worker, request: &R) -> R::Reply {
    once_read(worker, request).unwrap_or_else(|error| panic!("{}: {error}", R::METHOD))
}

/// Why `request` is refused.
fn refused<R: Request>(worker: &Worker, request: &R) -> String {
    let came = once_read(worker, request);
    came.err()
        .unwrap_or_else(|| panic!("{} was answered", R::METHOD))
}

fn joins(agent: &str, group: &str, no: u32) -> GroupMember {
    let place = Place::Own {};
    let group = group.into();
    GroupMember {
        agent: agent.into(),
        join: Some(Join { group, no, place }),
    }
}

/// Turn `n` of member `no` of `group`, in which the owner asks `text`.
fn turn(agent: &str, (group, no): (&str, u32), n: u64, text: &str) -> GroupTurn {
    let turn = format!("{n:016x}");
    let text = group_prompt::write(&group_prompt::Prompt {
        turn: turn.clone(),
        title: "Launch".into(),
        members: vec!["Api".into(), "Web".into()],
        entries: vec![group_prompt::Entry {
            from: group_prompt::From::Owner,
            to_you: true,
            at: "14:05".into(),
            reply_to: None,
            attached: 0,
            files: Vec::new(),
            cut: false,
            text: text.into(),
        }],
        ..group_prompt::Prompt::default()
    });
    GroupTurn {
        agent: agent.into(),
        group: group.into(),
        no,
        turn,
        text,
        files: Vec::new(),
        starts: false,
        unless_paused: false,
    }
}

/// How `of` stands.
fn read(worker: &Worker, of: &GroupTurn) -> TurnRead {
    let read = GroupRead {
        agent: of.agent.clone(),
        group: of.group.clone(),
        no: of.no,
        turn: of.turn.clone(),
        have: Vec::new(),
    };
    ask(worker, &read)
}

/// Waits until `of` stands as `done` says.
fn reads(
    worker: &Worker,
    of: &GroupTurn,
    what: &str,
    done: impl Fn(&TurnRead) -> bool,
) -> TurnRead {
    let mut last = read(worker, of);
    let started = std::time::Instant::now();
    while !done(&last) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(15),
            "timed out: {what}: {last:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        last = read(worker, of);
    }
    last
}

/// Takes `of` back.
fn stops(worker: &Worker, of: &GroupTurn, only_waiting: bool) -> StopState {
    let stop = GroupStop {
        agent: of.agent.clone(),
        group: of.group.clone(),
        no: of.no,
        turn: of.turn.clone(),
        only_waiting,
    };
    ask(worker, &stop).state
}

/// The tests are the keeper, so the worker's own does not run.
const NO_KEEPER: &str = "[features]\ngroups = false\n";

/// Each of `names` at rest on one worker.
fn team(names: &[&str]) -> Team {
    team_with("", names)
}

fn team_with(toml: &str, names: &[&str]) -> Team {
    Team::placed_with(
        &format!("{NO_KEEPER}{toml}"),
        names,
        |worker, _| (worker.dir.join("work"), None),
        &[
            // Its agents can be members all the same.
            ("VENDETTA_TEST_GROUP_MEMBERS", "1"),
            ("VENDETTA_TEST_INBOX_AGAIN_MS", "50"),
            ("VENDETTA_TEST_INBOX_RARELY_MS", "50"),
            ("VENDETTA_TEST_GROUP_SETTLE_MS", "500"),
            ("VENDETTA_TEST_QUEUE_SETTLE_MS", "50"),
            ("VENDETTA_TEST_LIMIT_RESUME_CHECK_MS", "100"),
            ("VENDETTA_TEST_LIMIT_RESUME_GRACE_MS", "20"),
        ]
        .into_iter()
        .chain(SOON)
        .collect::<Vec<_>>(),
    )
}

/// What `agent` took of its groups', in order.
fn taken(agent: &Agent) -> Vec<String> {
    let mut taken = agent.received();
    taken.retain(|text| text.starts_with(Own::Group.line()));
    taken
}

/// `name` took `of`, and works on it: its harness stored the prompt.
fn works(team: &Team, name: &str, of: &GroupTurn) {
    let agent = team.agent(name);
    wait("the turn arrives", || taken(agent).contains(&of.text));
    team.worker.prompt_record(agent, &of.text);
    team.run(name);
    reads(&team.worker, of, "it runs", |read| {
        read.state == TurnState::Running
    });
}

/// As [`works`], of a harness that names its messages: the id it has the prompt under.
fn works_as_saved(team: &Team, name: &str, of: &GroupTurn) -> String {
    let agent = team.agent(name);
    wait("the turn arrives", || taken(agent).contains(&of.text));
    let file = |name: &str| agent.dir.join(format!("{name}-{}", agent.pid));
    let id = std::fs::read_to_string(file("last-id")).unwrap();
    // Its record comes after the session's first line.
    let rows = json!([{"id": id, "row": "u1", "part": 0}]);
    std::fs::write(file("rows"), rows.to_string()).unwrap();
    team.worker.prompt_record(agent, &of.text);
    team.run(name);
    reads(&team.worker, of, "it runs", |read| {
        read.state == TurnState::Running
    });
    id
}

/// `name` ends its turn with `text`.
fn answers(team: &Team, name: &str, text: &str) {
    team.worker.answer_record(team.agent(name), text);
    team.set(name, json!({"state": "idle", "detail": "Done"}));
}

/// The owner types a private prompt into `name`, which works on it.
fn works_for_the_owner(team: &Team, name: &str) {
    team.worker.prompt_record(team.agent(name), "Go on");
    team.run(name);
}

/// `/clear` in `name`: the conversation its member is in from then on.
fn clears(team: &mut Team, name: &str, (group, no): (&str, u32)) -> String {
    let before = team.key[name].clone();
    team.agents.get_mut(name).unwrap().session = "after-clear".into();
    let folder = team
        .worker
        .agents_dir()
        .join("fixture-home/sessions/fixture");
    let header =
        json!({"type": "session", "id": "after-clear", "cwd": team.worker.dir.join("work")});
    std::fs::write(folder.join("9_after-clear.jsonl"), format!("{header}\n")).unwrap();
    team.set(name, json!({"session_id": "after-clear", "state": "idle"}));
    let mut now = String::new();
    wait("the membership follows", || {
        team.worker.call("list_agents", json!({})).unwrap();
        let groups = team.worker.run(group_members::checked).unwrap();
        (groups.get(group, no).unwrap().conversation).clone_into(&mut now);
        now != before
    });
    assert!(now.contains("after-clear"), "{now}");
    now
}

fn texts(read: &TurnRead) -> Vec<&str> {
    read.replies.iter().map(|reply| &*reply.text).collect()
}

#[test]
fn a_turn_is_given_once_and_its_reply_goes_to_the_group_alone_over_a_restart() {
    let team = team(&["api", "web"]);
    let key = team.key["api"].clone();
    let joined = ask(&team.worker, &joins(&key, "g", 1));
    assert_eq!((joined.ok, &*joined.name), (true, "api"), "{joined:?}");

    // Asked for twice at once, and again after.
    let first = turn(&key, ("g", 1), 1, "How far is the API?");
    std::thread::scope(|scope| {
        for call in [0, 1].map(|_| scope.spawn(|| ask(&team.worker, &first))) {
            call.join().unwrap();
        }
    });
    works(&team, "api", &first);

    let team = team.restarted();
    team.worker.seen_running(team.agent("api"));
    let again = ask(&team.worker, &first);
    assert_eq!(again.state, TurnState::Running, "{again:?}");
    assert_eq!(taken(team.agent("api")), [&*first.text]);
    answers(&team, "api", "GROUP_REPLY");
    let over = reads(&team.worker, &first, "it is over", |read| {
        read.state == TurnState::Over
    });
    assert_eq!((texts(&over), over.why), (vec!["GROUP_REPLY"], None));
    team.worker.seen_ended(team.agent("api"));

    // Another agent's turn that ended later alerts the owner, as this one did not.
    own_alerts(&team, "web", "WEB_REPLY");
    assert_eq!(team.alerted("api"), Vec::<Value>::new());
}

#[test]
fn a_turn_of_another_group_waits_for_the_end_of_the_first_over_a_restart() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    for group in ["g", "h"] {
        assert!(ask(&team.worker, &joins(&key, group, 1)).ok);
    }
    let first = turn(&key, ("g", 1), 1, "How far is the API?");
    ask(&team.worker, &first);
    works(&team, "api", &first);
    let second = turn(&key, ("h", 1), 2, "And the docs?");
    ask(&team.worker, &second);
    let waits = read(&team.worker, &second);
    assert_eq!(waits.state, TurnState::Waiting, "{waits:?}");
    assert_eq!(waits.waits_for, Some(TurnWait::Working), "{waits:?}");

    let team = team.restarted();
    team.worker.seen_running(team.agent("api"));
    assert_eq!(taken(team.agent("api")), [&*first.text]);
    answers(&team, "api", "GROUP_REPLY");
    works(&team, "api", &second);
    answers(&team, "api", "OTHER_REPLY");
    let over = reads(&team.worker, &second, "it is over", |read| {
        read.state == TurnState::Over
    });
    assert_eq!(texts(&over), ["OTHER_REPLY"]);
    // The next message ended the first for good, and its reply is still its own.
    let first = read(&team.worker, &first);
    assert!(first.closed, "{first:?}");
    assert_eq!(texts(&first), ["GROUP_REPLY"]);
    assert_eq!(taken(team.agent("api")).len(), 2);
}

/// The owner asks `name`, and its reply `text` alerts them.
fn own_alerts(team: &Team, name: &str, text: &str) {
    works_for_the_owner(team, name);
    answers(team, name, text);
    wait("its own reply alerts", || {
        json!(team.alerted(name)).to_string().contains(text)
    });
}

#[test]
fn an_agents_own_next_turn_after_a_groups_alerts() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    let of = turn(&key, ("g", 1), 1, "How far?");
    ask(&team.worker, &of);
    works(&team, "api", &of);
    answers(&team, "api", "GROUP_REPLY");
    reads(&team.worker, &of, "it is over", |read| {
        read.state == TurnState::Over
    });
    team.worker.seen_ended(team.agent("api"));
    own_alerts(&team, "api", "OWN_REPLY");
    let alerts = json!(team.alerted("api")).to_string();
    assert!(!alerts.contains("GROUP_REPLY"), "{alerts}");
}

/// Nobody could say that it arrived, or the worker ended before anybody did: its prompt and its reply
/// are in the transcript all the same.
#[test]
fn a_turn_that_may_have_arrived_is_over_with_the_reply_that_came_also_after_a_restart() {
    let mut team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    for (n, restarts, reply) in [(1, false, "FIRST_REPLY"), (2, true, "SECOND_REPLY")] {
        team.worker.prompt_record(team.agent("api"), "Go on");
        team.run("api");
        let of = turn(&key, ("g", 1), n, "How far?");
        assert_eq!(ask(&team.worker, &of).state, TurnState::Waiting);
        team.worker.run(|| {
            let row = || inbox::find(&of.turn).unwrap().unwrap();
            assert!(row().hands_on().unwrap());
            assert!(restarts || row().settle(State::MayHaveArrived, None).unwrap());
        });
        if restarts {
            team = team.restarted();
            team.worker.seen_running(team.agent("api"));
        }
        let lost = reads(&team.worker, &of, "nobody can say", |read| {
            read.state == TurnState::MayHaveArrived
        });
        assert!(!lost.closed && lost.replies.is_empty(), "{lost:?}");
        assert_eq!(stops(&team.worker, &of, false), StopState::Given);
        let groups = team.worker.run(group_members::checked).unwrap();
        let stopped = groups.get("g", 1).unwrap().stopped.as_ref();
        assert_eq!(stopped, Some(&of.turn));
        team.worker.prompt_record(team.agent("api"), &of.text);
        answers(&team, "api", reply);
        let over = reads(&team.worker, &of, "it is over", |read| {
            read.state == TurnState::Over
        });
        assert_eq!((texts(&over), over.why), (vec![reply], None));
        assert!(taken(team.agent("api")).is_empty(), "it is not given again");
    }
}

/// Send now ends the turn that runs, and the group's goes after that, in one of its own.
#[test]
fn send_now_puts_a_groups_turn_into_no_turn_that_runs() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    team.worker.prompt_record(team.agent("api"), "Go on");
    team.run("api");
    let of = turn(&key, ("g", 1), 1, "How far?");
    ask(&team.worker, &of);
    let id = team.listed("api")["id"].clone();
    let ended = team
        .worker
        .call("interrupt_agent", json!({"id": id, "held": of.turn}))
        .unwrap();
    assert_eq!(ended["interrupt_sent"], true, "{ended}");
    // Its harness still ends that turn.
    let waits = ask(&team.worker, &of);
    assert_eq!(waits.state, TurnState::Waiting, "{waits:?}");
    assert!(taken(team.agent("api")).is_empty());
    team.set("api", json!({"state": "idle", "detail": "Interrupted"}));
    works(&team, "api", &of);
    answers(&team, "api", "GROUP_REPLY");
    let over = reads(&team.worker, &of, "it is over", |read| {
        read.state == TurnState::Over
    });
    assert_eq!(texts(&over), ["GROUP_REPLY"]);
    assert_eq!(taken(team.agent("api")), [&*of.text]);
}

#[test]
fn a_turn_waits_for_the_owner_before_it_is_given_and_while_it_runs() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));

    // Before it is given.
    let first = turn(&key, ("g", 1), 1, "How far?");
    let resets_ms = chrono::Utc::now().timestamp_millis() + 60 * 60 * 1000;
    team.set("api", json!({"state": "approval", "detail": "Run it?"}));
    ask(&team.worker, &first);
    for (changes, waits) in [
        (json!({}), TurnWait::Approval),
        (
            json!({"state": "limited", "limit_resets_ms": resets_ms}),
            TurnWait::Limit,
        ),
        (
            json!({"state": "input", "question_pending": true, "limit_resets_ms": null}),
            TurnWait::Question,
        ),
    ] {
        team.worker.status(team.agent("api"), changes);
        let read = reads(&team.worker, &first, "it waits", |read| {
            read.waits_for == Some(waits)
        });
        assert_eq!(read.state, TurnState::Waiting);
        assert_eq!(
            read.resets_ms,
            (waits == TurnWait::Limit).then_some(resets_ms)
        );
    }
    assert!(taken(team.agent("api")).is_empty());

    // While it runs.
    team.set(
        "api",
        json!({"state": "idle", "detail": "Done", "question_pending": false}),
    );
    works(&team, "api", &first);
    team.set("api", json!({"state": "approval", "detail": "Run it?"}));
    let asks = reads(&team.worker, &first, "it asks", |read| {
        read.waits_for.is_some()
    });
    let now = (asks.state, asks.waits_for);
    assert_eq!(now, (TurnState::Running, Some(TurnWait::Approval)));
    team.run("api");
    answers(&team, "api", "GROUP_REPLY");
    reads(&team.worker, &first, "it is over", |read| {
        read.state == TurnState::Over
    });
}

#[test]
fn an_agents_manager_hears_nothing_of_a_groups_turn() {
    let team = team(&["lead", "api", "web"]);
    team.assign("lead", &["api", "web"]);
    team.set("lead", json!({"state": "idle", "detail": "Done"}));
    wait("the manager rests", || team.state("lead") == "idle");
    let before = team.typed("lead").len();
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    let first = turn(&key, ("g", 1), 1, "How far?");
    ask(&team.worker, &first);
    works(&team, "api", &first);
    team.set("api", json!({"state": "approval", "detail": "Run it?"}));
    wait("its approval alerts the owner", || {
        !team.alerted("api").is_empty()
    });
    team.run("api");
    answers(&team, "api", "GROUP_REPLY");
    reads(&team.worker, &first, "it is over", |read| {
        read.state == TurnState::Over
    });
    team.worker.seen_ended(team.agent("api"));

    // The manager is told of another member's turn that ended later, and of its own next one.
    for (name, text) in [("web", "WEB_REPLY"), ("api", "OWN_REPLY")] {
        team.worker.prompt_record(team.agent(name), "Go on");
        team.run(name);
        answers(&team, name, text);
        let told = team.typed_after("lead", before, "the manager's notice", |told| {
            told.contains(text)
        });
        assert!(!told.contains("GROUP_REPLY"), "{told}");
        team.set("lead", json!({"state": "idle", "detail": "Done"}));
    }
}

/// Its harness stores the owner's prompt with the reply, so that the log reads neither before the
/// turn is over: the last it has is the group's.
#[test]
fn the_owners_turn_after_a_groups_alerts_though_the_log_has_not_read_its_prompt() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    let of = turn(&key, ("g", 1), 1, "How far?");
    ask(&team.worker, &of);
    works(&team, "api", &of);
    answers(&team, "api", "GROUP_REPLY");
    reads(&team.worker, &of, "it is over", |read| {
        read.state == TurnState::Over
    });
    team.worker.seen_ended(team.agent("api"));
    team.turn("api", "OWN_REPLY");
    wait("its own reply alerts", || {
        json!(team.alerted("api")).to_string().contains("OWN_REPLY")
    });
    let alerts = json!(team.alerted("api")).to_string();
    assert!(!alerts.contains("GROUP_REPLY"), "{alerts}");
}

#[test]
fn a_member_goes_on_with_its_process_and_a_turn_says_that_its_agent_left() {
    let mut team = team(&["api", "web"]);
    let (key, web) = (team.key["api"].clone(), team.key["web"].clone());
    ask(&team.worker, &joins(&key, "g", 1));
    ask(&team.worker, &joins(&web, "g", 2));

    // It exits during its turn; the next waits for it.
    let left = turn(&web, ("g", 2), 1, "How far?");
    ask(&team.worker, &left);
    works(&team, "web", &left);
    team.agent("web").kill();
    let over = reads(&team.worker, &left, "it is over", |read| {
        read.state == TurnState::Over
    });
    assert_eq!((over.why, over.closed), (Some(TurnEnd::Exited), true));
    let next = turn(&web, ("g", 2), 2, "And now?");
    ask(&team.worker, &next);
    let waits = read(&team.worker, &next);
    assert_eq!(waits.state, TurnState::Waiting);
    assert_eq!(waits.waits_for, Some(TurnWait::Exited));

    // `/clear` in the other, at rest: a turn for the old conversation is not taken, and says which
    // it has now.
    let now = clears(&mut team, "api", ("g", 1));
    let before = turn(&key, ("g", 1), 3, "How far?");
    let unknown = ask(&team.worker, &before);
    assert_eq!(unknown.state, TurnState::Unknown, "{unknown:?}");
    assert_eq!(unknown.conversation, now);
    let asked = turn(&now, ("g", 1), 3, "How far?");
    let given = ask(&team.worker, &asked).state;
    // Its agent rests, so it may have it by now.
    assert!(
        matches!(given, TurnState::Waiting | TurnState::Given),
        "{given:?}"
    );
    works(&team, "api", &asked);
    answers(&team, "api", "GROUP_REPLY");
    let over = reads(&team.worker, &asked, "it is over", |read| {
        read.state == TurnState::Over
    });
    assert_eq!(texts(&over), ["GROUP_REPLY"]);
    assert_eq!(taken(team.agent("api")), [&*asked.text]);
}

/// Nor does it end what the owner asked.
#[test]
fn a_stop_of_a_turn_that_waits_or_is_not_here_yet_holds_over_a_restart() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    works_for_the_owner(&team, "api");
    let waits = turn(&key, ("g", 1), 1, "How far?");
    assert_eq!(ask(&team.worker, &waits).state, TurnState::Waiting);
    assert_eq!(stops(&team.worker, &waits, false), StopState::Cancelled);
    // Its stop overtakes it.
    let late = turn(&key, ("g", 1), 2, "And now?");
    assert_eq!(stops(&team.worker, &late, true), StopState::Cancelled);

    let team = team.restarted();
    team.worker.seen_running(team.agent("api"));
    for of in [&waits, &late] {
        assert_eq!(ask(&team.worker, of).state, TurnState::Cancelled);
    }
    assert_eq!(team.agent("api").interrupts(), 0);
    assert_eq!(team.state("api"), "running");
    // Nor is either given once its agent rests: only the next is.
    answers(&team, "api", "OWN_REPLY");
    let next = turn(&key, ("g", 1), 3, "Go");
    ask(&team.worker, &next);
    works(&team, "api", &next);
    assert_eq!(taken(team.agent("api")), [&*next.text]);
}

/// A stop ends the turn it names and never what the owner asked.
#[test]
fn a_stop_ends_its_own_turn_for_good_and_no_other() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    let runs = turn(&key, ("g", 1), 3, "Go");
    ask(&team.worker, &runs);
    works(&team, "api", &runs);
    assert_eq!(taken(team.agent("api")), [&*runs.text]);
    assert_eq!(stops(&team.worker, &runs, true), StopState::Given);
    assert_eq!(team.agent("api").interrupts(), 0);
    assert_eq!(stops(&team.worker, &runs, false), StopState::Given);
    assert_eq!(team.agent("api").interrupts(), 1);
    team.set("api", json!({"state": "idle", "detail": "Interrupted"}));
    reads(&team.worker, &runs, "it is over", |read| {
        read.state == TurnState::Over
    });
    assert_eq!(stops(&team.worker, &runs, false), StopState::Given);
    let over = read(&team.worker, &runs);
    assert_eq!(over.state, TurnState::Over, "it stays over");

    works_for_the_owner(&team, "api");
    assert_eq!(stops(&team.worker, &runs, false), StopState::Given);
    assert_eq!(team.agent("api").interrupts(), 1, "the owner's goes on");
    answers(&team, "api", "OWN_REPLY");

    let last = turn(&key, ("g", 1), 4, "Go on");
    ask(&team.worker, &last);
    works(&team, "api", &last);
    // The log has not read yet what the owner typed.
    team.worker.prompt_record(team.agent("api"), "Go on");
    assert_eq!(stops(&team.worker, &last, false), StopState::Given);
    assert_eq!(team.agent("api").interrupts(), 1, "the owner's goes on");
}

/// Behind its group's own turn it is only next; "working" is for what is none of the group's.
#[test]
fn a_turn_waits_for_other_work_only_behind_what_is_not_its_groups() {
    // SAFETY: before this test's process has any other thread.
    unsafe { std::env::set_var(vendetta_layers_testing::fixture::SAVES_MESSAGES, "1") };
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    let first = turn(&key, ("g", 1), 1, "How far is the API?");
    ask(&team.worker, &first);
    works_as_saved(&team, "api", &first);
    let second = turn(&key, ("g", 1), 2, "And the docs?");
    ask(&team.worker, &second);
    let waits = read(&team.worker, &second);
    assert_eq!(waits.state, TurnState::Waiting, "{waits:?}");
    assert_eq!(waits.waits_for, None);
    works_for_the_owner(&team, "api");
    reads(&team.worker, &second, "it waits for the owner's", |read| {
        read.waits_for == Some(TurnWait::Working)
    });
}

/// A stop names its turn to a harness that knows its messages: what was typed there since goes on.
#[test]
fn a_stop_names_its_turn_to_the_harness() {
    // SAFETY: before this test's process has any other thread.
    unsafe { std::env::set_var(vendetta_layers_testing::fixture::SAVES_MESSAGES, "1") };
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    let api = team.agent("api");
    ask(&team.worker, &joins(&key, "g", 1));
    let runs = turn(&key, ("g", 1), 1, "Go");
    ask(&team.worker, &runs);
    let id = works_as_saved(&team, "api", &runs);
    std::fs::write(api.dir.join("typed-over"), "").unwrap();
    let stop = GroupStop {
        agent: key.clone(),
        group: "g".into(),
        no: 1,
        turn: runs.turn.clone(),
        only_waiting: false,
    };
    // The keeper asks again.
    let error = refused(&team.worker, &stop);
    assert!(error.contains("does not run any more"), "{error}");
    assert_eq!(api.interrupts(), 0);
    std::fs::remove_file(api.dir.join("typed-over")).unwrap();
    assert_eq!(stops(&team.worker, &runs, false), StopState::Given);
    let ended = std::fs::read_to_string(api.dir.join(format!("interrupts-{}.log", api.pid)));
    assert_eq!(ended.unwrap().trim(), id);
}

/// A stop of a turn that its harness took and has not begun: what runs is the owner's.
#[test]
fn a_stop_takes_back_a_turn_that_has_not_begun_and_ends_nothing_else() {
    // SAFETY: before this test's process has any other thread.
    unsafe { std::env::set_var(vendetta_layers_testing::fixture::SAVES_MESSAGES, "1") };
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    let api = team.agent("api");
    ask(&team.worker, &joins(&key, "g", 1));
    // Typed just before the turn came, as its agent still read idle.
    team.worker.prompt_record(api, "Go on");
    let held = turn(&key, ("g", 1), 1, "How far?");
    ask(&team.worker, &held);
    wait("the turn is handed over", || {
        taken(api).contains(&held.text)
    });
    team.run("api");
    reads(&team.worker, &held, "it is given", |read| {
        read.state == TurnState::Given
    });
    let stop = GroupStop {
        agent: key.clone(),
        group: "g".into(),
        no: 1,
        turn: held.turn.clone(),
        only_waiting: false,
    };
    // Its harness does not give it back: the keeper asks again.
    let error = refused(&team.worker, &stop);
    assert!(error.contains("not begun yet"), "{error}");
    assert_eq!(api.interrupts(), 0, "the owner's goes on");
    std::fs::write(api.dir.join("holds"), "").unwrap();
    assert_eq!(stops(&team.worker, &held, false), StopState::Cancelled);
    assert!(api.dir.join(format!("withdrawn-{}", api.pid)).exists());
    assert_eq!(api.interrupts(), 0, "the owner's goes on");
    answers(&team, "api", "OWN_REPLY");
    assert_eq!(ask(&team.worker, &held).state, TurnState::Cancelled);
}

/// What `of` says as it is saved, and its one file.
fn saved(worker: &Worker, of: &GroupTurn) -> (String, String) {
    let message = worker.run(|| inbox::find(&of.turn)).unwrap().unwrap();
    let [file] = &message.kept.files[..] else {
        panic!("{:?}", message.kept.files)
    };
    (message.text, file.clone())
}

#[test]
fn a_turn_goes_with_its_files_or_not_at_all() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    let with_a_file = |n: u64| {
        let mut of = turn(&key, ("g", 1), n, "");
        let piece = json!({"id": "", "offset": 0, "size": 3, "data": "YWJj", "extension": "txt"});
        let file = GroupFile {
            agent: key.clone(),
            group: "g".into(),
            no: 1,
            turn: of.turn.clone(),
            file: serde_json::from_value(piece).unwrap(),
        };
        let path = ask(&team.worker, &file).path.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "abc");
        let named = path.to_str().unwrap().to_owned();
        of.text = turn(&key, ("g", 1), n, &format!("See {named}")).text;
        of.files = vec![named];
        (of, path)
    };
    works_for_the_owner(&team, "api");
    let [(lost, _), (mut whole, _)] = [1, 2].map(with_a_file);
    for of in [&lost, &whole] {
        assert_eq!(ask(&team.worker, of).state, TurnState::Waiting);
    }
    let (_, gone) = saved(&team.worker, &lost);
    std::fs::remove_file(gone).unwrap();
    // It is given with its file's name as the agent's own.
    let (text, file) = saved(&team.worker, &whole);
    assert!(
        text.contains(&file) && !text.contains(&whole.files[0]),
        "{text}"
    );
    whole.text = text;
    answers(&team, "api", "OWN_REPLY");
    works(&team, "api", &whole);
    assert_eq!(read(&team.worker, &lost).state, TurnState::Refused);
    assert_eq!(stops(&team.worker, &lost, false), StopState::Cancelled);
    assert_eq!(taken(team.agent("api")), [&*whole.text]);
}

/// A turn takes the files staged for it, also after a restart, and no other of this computer's.
#[test]
fn a_turn_takes_only_its_own_files() {
    let team = team(&["api", "web"]);
    let (key, web) = (team.key["api"].clone(), team.key["web"].clone());
    for (agent, group, no) in [(&key, "g", 1), (&key, "h", 1), (&web, "g", 2)] {
        ask(&team.worker, &joins(agent, group, no));
    }
    let piece = json!({"id": "", "offset": 0, "size": 3, "data": "YWJj", "extension": "txt"});
    let staged = |agent: &str, member: (&str, u32), n: u64| {
        let file = GroupFile {
            agent: agent.into(),
            group: member.0.into(),
            no: member.1,
            turn: turn(agent, member, n, "").turn,
            file: serde_json::from_value(piece.clone()).unwrap(),
        };
        let path = ask(&team.worker, &file).path.unwrap();
        path.to_str().unwrap().to_owned()
    };
    let names = |file: &str| {
        let mut of = turn(&key, ("g", 1), 1, &format!("See {file}"));
        of.files = vec![file.to_owned()];
        of
    };
    let upload = |id: &str| {
        let mut args = piece.clone();
        args["id"] = json!(id);
        let staged = team.worker.as_agent(&team.owner, "stage_agent_file", args);
        staged.unwrap()["path"].as_str().unwrap().to_owned()
    };
    let others = [
        ("the owner's", upload(&key)),
        ("another turn's", staged(&key, ("g", 1), 2)),
        ("another member's", staged(&web, ("g", 2), 1)),
        ("another group's", staged(&key, ("h", 1), 1)),
    ];
    works_for_the_owner(&team, "api");
    for (whose, file) in &others {
        let refused = refused(&team.worker, &names(file));
        assert!(refused.contains("group_files"), "{whose}: {refused}");
    }
    let own = staged(&key, ("g", 1), 1);
    let of = names(&own);
    let team = team.restarted();
    assert_eq!(ask(&team.worker, &of).state, TurnState::Waiting);
    assert_eq!(ask(&team.worker, &of).state, TurnState::Waiting);
    let (_, own) = saved(&team.worker, &of);
    assert!(std::path::Path::new(&own).exists());
    assert_eq!(stops(&team.worker, &of, false), StopState::Cancelled);
    assert!(!std::path::Path::new(&own).exists());
    for (whose, file) in &others {
        assert!(std::path::Path::new(file).exists(), "{whose}");
    }
}

/// What waited for the old conversation goes into no other, and what ran in it is over.
#[test]
fn a_clear_ends_the_turn_that_runs_and_leaves_the_one_that_waits_to_its_keeper() {
    let mut team = team(&["api"]);
    let key = team.key["api"].clone();
    for group in ["g", "h"] {
        ask(&team.worker, &joins(&key, group, 1));
    }
    let runs = turn(&key, ("g", 1), 1, "How far?");
    ask(&team.worker, &runs);
    works(&team, "api", &runs);
    let waits = turn(&key, ("h", 1), 2, "And the docs?");
    ask(&team.worker, &waits);
    let now = clears(&mut team, "api", ("h", 1));

    let over = reads(&team.worker, &runs, "it is over", |read| {
        read.state == TurnState::Over
    });
    assert_eq!((over.why, over.closed), (Some(TurnEnd::Cleared), true));
    let stands = read(&team.worker, &waits);
    assert_eq!(
        (stands.state, stands.waits_for, &stands.conversation),
        (TurnState::Waiting, Some(TurnWait::Cleared), &now)
    );
    assert_eq!(stops(&team.worker, &waits, true), StopState::Cancelled);
    let anew = turn(&now, ("h", 1), 3, "And the docs?");
    ask(&team.worker, &anew);
    works(&team, "api", &anew);
    assert_eq!(taken(team.agent("api")), [&*runs.text, &*anew.text]);
}

#[test]
fn a_stopped_turn_is_not_gone_on_with_after_the_limit() {
    let team = team_with("[harnesses]\nresume_after_limit = true\n", &["api", "web"]);
    let turns = [("api", 1), ("web", 2)].map(|(name, no)| {
        let key = &team.key[name];
        ask(&team.worker, &joins(key, "g", no));
        let of = turn(key, ("g", no), no.into(), "Go");
        ask(&team.worker, &of);
        works(&team, name, &of);
        of
    });
    let limited = |name: &str, for_ms: i64| {
        let resets_ms = chrono::Utc::now().timestamp_millis() + for_ms;
        let changes = json!({"state": "limited", "limit_resets_ms": resets_ms});
        team.set(name, changes);
    };
    for name in ["api", "web"] {
        limited(name, 60 * 60 * 1000);
    }
    for of in &turns {
        reads(&team.worker, of, "it waits for the limit", |read| {
            read.waits_for == Some(TurnWait::Limit)
        });
    }
    assert_eq!(stops(&team.worker, &turns[0], false), StopState::Given);
    let goes_on = vendetta_protocol::prompt_lines::LIMIT_RESET;
    // Long enough that a check sees it limited until then: only such a one goes on.
    limited("api", 500);
    wait("its limit is over", || team.state("api") != "limited");
    // From here on it counts how long that rests.
    read(&team.worker, &turns[0]);
    // A check that sees the other limited from now on finds this one's over too.
    let mut since = None::<std::time::Instant>;
    wait("the other goes on", || {
        if since.is_none_or(|since| since.elapsed() > std::time::Duration::from_secs(2)) {
            limited("web", 300);
            since = Some(std::time::Instant::now());
        }
        team.typed("web").contains(goes_on)
    });
    assert!(!team.typed("api").contains(goes_on));
    let over = reads(&team.worker, &turns[0], "it is over", |read| {
        read.state == TurnState::Over
    });
    assert!(over.replies.is_empty(), "{over:?}");
}

/// What waits is taken back, what runs answers in the agent's own chat, and one added again is
/// another member.
#[test]
fn a_member_that_left_takes_no_turn_and_its_replies_are_its_owners() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    for group in ["g", "h"] {
        ask(&team.worker, &joins(&key, group, 1));
    }
    works_for_the_owner(&team, "api");
    let waiting = [("g", 1), ("h", 2)].map(|(group, n)| {
        let of = turn(&key, (group, 1), n, "How far?");
        assert_eq!(ask(&team.worker, &of).state, TurnState::Waiting);
        of
    });
    // Its keeper keeps no `h`; and it is taken out of `g`, asked for twice.
    let groups = vec!["g".to_owned()];
    ask(&team.worker, &GroupKept { groups });
    let left = |no| GroupLeave {
        group: "g".into(),
        no,
    };
    assert_eq!(read(&team.worker, &waiting[0]).state, TurnState::Waiting);
    for _ in 0..2 {
        ask(&team.worker, &left(1));
    }
    for of in &waiting {
        let row = team.worker.run(|| inbox::find(&of.turn)).unwrap().unwrap();
        assert_eq!(row.state, State::Cancelled);
        let refused = refused(&team.worker, of);
        assert!(refused.contains("not in the group"), "{refused}");
    }
    answers(&team, "api", "FIRST_REPLY");

    ask(&team.worker, &joins(&key, "g", 2));
    let runs = turn(&key, ("g", 2), 3, "Go");
    ask(&team.worker, &runs);
    works(&team, "api", &runs);
    assert_eq!(taken(team.agent("api")), [&*runs.text]);
    ask(&team.worker, &left(2));
    answers(&team, "api", "LATER_REPLY");
    wait("its reply alerts", || {
        json!(team.alerted("api"))
            .to_string()
            .contains("LATER_REPLY")
    });
}

/// The rows went with the file: the transcript alone says that it was given.
#[test]
fn a_turn_is_not_given_again_once_the_log_is_built_anew() {
    let mut team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    let of = turn(&key, ("g", 1), 1, "How far?");
    ask(&team.worker, &of);
    works(&team, "api", &of);
    answers(&team, "api", "GROUP_REPLY");
    reads(&team.worker, &of, "it is over", |read| {
        read.state == TurnState::Over
    });
    let log = team.worker.state().join("log");
    assert!(log.is_dir());
    let next = team.worker.leave(&[]).unwrap();
    std::fs::remove_dir_all(log).unwrap();
    team.worker.come_back(next).unwrap();
    let again = ask(&team.worker, &of);
    assert_ne!(again.state, TurnState::Waiting, "{again:?}");
    let over = reads(&team.worker, &of, "it is over", |read| {
        read.state == TurnState::Over
    });
    assert_eq!(texts(&over), ["GROUP_REPLY"]);
    assert_eq!(taken(team.agent("api")), [&*of.text]);
}

/// Its harness may still send the last one back.
#[test]
fn a_reply_is_handed_over_once_its_agent_rests() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    let of = turn(&key, ("g", 1), 1, "How far?");
    ask(&team.worker, &of);
    works(&team, "api", &of);
    team.worker.answer_record(team.agent("api"), "GROUP_REPLY");
    wait("the log has it", || {
        team.worker.run(|| message_log::turns::is_read(&key))
    });
    let runs = read(&team.worker, &of);
    assert_eq!((runs.state, texts(&runs)), (TurnState::Running, vec![]));
    team.set("api", json!({"state": "idle", "detail": "Done"}));
    let over = reads(&team.worker, &of, "it is over", |read| {
        read.state == TurnState::Over
    });
    assert_eq!(texts(&over), ["GROUP_REPLY"]);
}

/// Nothing waited while the first ran, so nobody here saw it run.
#[test]
fn a_turn_after_one_that_is_over_does_not_wait_as_for_one_that_nobody_saw() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    for n in 1..=2 {
        let of = turn(&key, ("g", 1), n, "How far?");
        ask(&team.worker, &of);
        works(&team, "api", &of);
        answers(&team, "api", "GROUP_REPLY");
        reads(&team.worker, &of, "it is over", |read| {
            read.state == TurnState::Over
        });
    }
}

#[test]
fn neither_an_agent_nor_the_owner_nor_a_plugin_calls_as_the_keeper() {
    let team = team(&["api"]);
    let key = team.key["api"].clone();
    ask(&team.worker, &joins(&key, "g", 1));
    let plugin = team.worker.scripted_plugin();
    team.worker
        .configure(&format!("{NO_KEEPER}{plugin}"))
        .unwrap();
    let asked = turn(&key, ("g", 1), 1, "Go");
    let of = json!({"agent": key, "group": "g", "no": 1, "turn": asked.turn});
    let mut file = of.clone();
    file["file"] = json!({"id": "", "offset": 0, "size": 3, "data": "YWJj", "extension": "txt"});
    let calls: [_; CALLS.len()] = [
        serde_json::to_value(joins(&key, "mine", 1)).unwrap(),
        serde_json::to_value(&asked).unwrap(),
        of.clone(),
        of,
        file,
        json!({"group": "g", "no": 1}),
        json!({"groups": []}),
    ];
    let before = team.worker.run(group_members::checked).unwrap();
    for (method, params) in CALLS.into_iter().zip(calls) {
        let params = || params.clone();
        for (who, called) in [
            (
                "the agent",
                team.worker.as_agent(team.agent("api"), method, params()),
            ),
            ("the owner", team.as_owner(method, params())),
            ("a client", team.worker.call(method, params())),
            (
                "a plugin",
                team.worker.plugin_call(Some((method, params()))),
            ),
        ] {
            let error = format!("{:#}", called.expect_err(who));
            assert!(error.contains("owner_only"), "{who}, {method}: {error}");
        }
    }
    assert_eq!(team.worker.run(group_members::checked).unwrap(), before);
    assert_eq!(read(&team.worker, &asked).state, TurnState::Unknown);
    assert_eq!(team.typed("api"), "");
}
