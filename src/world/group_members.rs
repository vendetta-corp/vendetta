//! A group's member on a running worker, its keeper a script in the worker's
//! own process (docs/protocol.md, "Group members"): a turn is submitted once
//! and only to an agent at rest, quiet in its own chat, and its records hold
//! over a restart of the worker.

use super::{team_relay::Team, worker::Worker, *};
use anyhow::Result;
use vendetta_agents::agents::{group_members, handle, limit_resume, restarts};
use vendetta_protocol::{group_prompt, rpc::groups::*};

const GROUP: &str = "g1";

/// Calls `request` as the keeper in `worker`'s process does.
fn try_ask<R: vendetta_protocol::rpc::Request>(worker: &Worker, request: &R) -> Result<R::Reply> {
    worker.run(|| {
        let terminals =
            vendetta_agents::terminals::terminal::open(Some(worker.dir.join("tmux.sock")))?;
        let mut control = handle::open(terminals, handle::Open::default());
        handle::request(&mut *control, request)
    })
}

pub(super) fn ask<R: vendetta_protocol::rpc::Request>(worker: &Worker, request: &R) -> R::Reply {
    try_ask(worker, request).unwrap_or_else(|error| panic!("{}: {error:#}", R::METHOD))
}

fn member(no: u32) -> Member {
    Member {
        group: GROUP.into(),
        no,
        place: Place::Own {},
    }
}

fn join(worker: &Worker, agent: &str, no: u32) -> MemberState {
    let joined = ask(
        worker,
        &GroupMember {
            agent: agent.into(),
            join: Some(member(no)),
        },
    );
    assert!(joined.ok, "{joined:?}");
    joined
}

/// Turn `n`'s ID.
pub(super) fn turn(n: u64) -> String {
    format!("{n:016x}")
}

/// The prompt of turn `n`: the owner asks `text`.
pub(super) fn prompt(n: u64, text: &str) -> String {
    group_prompt::write(&group_prompt::Prompt {
        turn: turn(n),
        title: "Launch".into(),
        members: vec!["Api".into(), "Web".into()],
        entries: vec![group_prompt::Entry {
            from: group_prompt::From::Owner,
            to_you: true,
            at: "14:05".into(),
            reply_to: None,
            attached: 0,
            cut: false,
            text: text.into(),
        }],
        ..group_prompt::Prompt::default()
    })
}

/// Member `no`'s turn `n` in `conversation`, which asks `text`.
fn start(conversation: &str, no: u32, n: u64, text: &str) -> GroupTurnStart {
    GroupTurnStart {
        agent: conversation.into(),
        member: member(no),
        turn: turn(n),
        conversation: conversation.into(),
        text: Some(prompt(n, text)),
        files: Vec::new(),
        resume: None,
    }
}

fn stop(conversation: &str, no: u32, n: u64) -> GroupTurnStop {
    GroupTurnStop {
        agent: conversation.into(),
        member: member(no),
        turn: turn(n),
    }
}

/// `names` on one worker, each at rest, writing what it takes to its
/// transcript and working on it; in tmux when `tmux`.
fn team(names: &[&str], tmux: bool, config: &str) -> Team {
    let team = Team::placed_with(
        config,
        names,
        |worker, _| (worker.dir.join("work"), tmux.then_some("work")),
        &[
            ("VENDETTA_TEST_LIMIT_RESUME_CHECK_MS", "50"),
            // Never in the test's time, so a resume that is due stays so.
            ("VENDETTA_TEST_LIMIT_RESUME_GRACE_MS", "600000"),
        ],
    );
    std::fs::write(team.worker.agents_dir().join("records"), "").unwrap();
    team
}

/// `name` works on turn `n`, which its harness calls `tN`, and its record has
/// changed since that started.
fn works(team: &Team, name: &str, n: u64) {
    let runs = |detail: &str| {
        let harness_turn = format!("t{n}");
        team.set(
            name,
            json!({"state": "running", "detail": detail, "turn": harness_turn}),
        );
    };
    runs("Working");
    wait("the turn is known by its harness's id", || {
        team.listed(name);
        let groups = team.worker.run(group_members::current);
        let latest = groups.turn(&turn(n)).unwrap().latest.as_ref();
        latest.is_some_and(|latest| latest.harness_turn.is_some())
    });
    runs("Tool: build");
}

/// What `agent` took of the group's.
fn group_prompts(agent: &Agent) -> Vec<String> {
    let mut taken = agent.received();
    taken.retain(|text| text.starts_with(group_prompt::OPENS));
    taken
}

#[test]
fn a_turn_is_sent_once_whatever_becomes_of_its_answer() {
    let team = team(&["api"], false, "");
    let key = team.key["api"].clone();
    let joined = join(&team.worker, &key, 1);
    assert_eq!(joined.conversation, key);
    assert_eq!(joined.name, "api");
    assert_eq!(joined.place, Some(Place::Own {}));
    assert!(joined.cursor.is_some(), "{joined:?}");

    // Two calls for one turn at once: one submits, both answer the same.
    let first = start(&key, 1, 1, "How far is the API?");
    let answers = std::thread::scope(|scope| {
        [0, 1]
            .map(|_| scope.spawn(|| ask(&team.worker, &first)))
            .map(|call| call.join().unwrap())
    });
    assert!(answers[0].taken, "{answers:?}");
    assert_eq!(answers[0], answers[1]);
    let agent = team.agent("api");
    assert_eq!(group_prompts(agent), [first.text.clone().unwrap()]);
    // Another member's call cannot take its answer.
    let other = GroupTurnStart {
        member: member(2),
        ..first.clone()
    };
    try_ask(&team.worker, &other).unwrap_err();
    // Nor can a text that is not this turn's go under its ID.
    let another = GroupTurnStart {
        text: Some(prompt(2, "How far is the API?")),
        ..first.clone()
    };
    try_ask(&team.worker, &another).unwrap_err();
    // A keeper that lost the text asks with the ID alone: the same answer,
    // and one that never came is refused for good.
    let asks = |n: u64| GroupTurnStart {
        text: None,
        conversation: String::new(),
        ..start(&key, 1, n, "")
    };
    assert_eq!(ask(&team.worker, &asks(1)), answers[0]);
    team.set("api", json!({"state": "idle", "detail": "Done"}));
    let unsent = ask(&team.worker, &asks(9));
    assert_eq!(unsent.reason, Some(Why::Unsent), "{unsent:?}");
    let late = start(&key, 1, 9, "Too late");
    assert_eq!(ask(&team.worker, &late), unsent);

    // One that was taken is, though the worker could not save that.
    let records = team.worker.agents_dir().join("records");
    std::fs::remove_file(&records).unwrap();
    let unsaved = start(&key, 1, 3, "And the tests?");
    let lock = team.worker.state().join("group-members.lock");
    let aside = lock.with_extension("old");
    let answer = std::thread::scope(|scope| {
        let call = scope.spawn(|| ask(&team.worker, &unsaved));
        wait("its prompt arrives", || group_prompts(agent).len() == 2);
        std::fs::rename(&lock, &aside).unwrap();
        std::fs::create_dir(&lock).unwrap();
        let text = unsaved.text.as_deref().unwrap();
        team.worker.record(&agent.session, "user", text);
        call.join().unwrap()
    });
    assert!(answer.taken, "{answer:?}");
    std::fs::remove_dir(&lock).unwrap();
    std::fs::rename(&aside, &lock).unwrap();
    std::fs::write(&records, "").unwrap();
    assert!(ask(&team.worker, &unsaved).not_confirmed);
    assert_eq!(group_prompts(agent).len(), 2, "never sent again");

    // The next goes to a worker that stopped between its record and its
    // answer: what became of it only the transcript says, so not again.
    team.set("api", json!({"state": "idle", "detail": "Done"}));
    let second = start(&key, 1, 2, "And the docs?");
    team.worker.run(|| {
        group_members::update(|groups| {
            let turn = groups.turn("0000000000000001").unwrap().clone();
            groups.claim(group_members::Turn {
                id: second.turn.clone(),
                state: group_members::State::Sending,
                answer: None,
                ..turn
            })
        })
        .unwrap()
    });
    let saved = team.worker.state().join("group-members.json");
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(!text.contains("API?") && !text.contains("Launch"), "{text}");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&saved).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let team = team.restarted();
    assert_eq!(ask(&team.worker, &first), answers[0]);
    let unknown = ask(&team.worker, &second);
    assert!(unknown.not_confirmed && !unknown.taken, "{unknown:?}");
    let sent = [first.text.unwrap(), unsaved.text.unwrap()];
    assert_eq!(group_prompts(team.agent("api")), sent);
}

#[test]
fn an_agent_not_at_rest_is_sent_nothing_and_the_answer_says_why() {
    let team = team(&["api"], false, "[harnesses]\nresume_after_limit = true\n");
    let key = team.key["api"].clone();
    join(&team.worker, &key, 1);
    let mut n = 0;
    let mut refused = |changes: Value, why: Why| {
        n += 1;
        team.set("api", changes);
        let answer = ask(&team.worker, &start(&key, 1, n, "Anything new?"));
        assert!(answer.rejected && !answer.taken, "{why:?}: {answer:?}");
        assert_eq!(answer.reason, Some(why), "{answer:?}");
        // Under the same ID it stays refused, whatever the agent does now.
        assert_eq!(
            ask(&team.worker, &start(&key, 1, n, "Anything new?")),
            answer
        );
        answer
    };
    refused(
        json!({"state": "running", "detail": "Working"}),
        Why::Working,
    );
    refused(
        json!({"state": "input", "question_pending": true, "detail": "Which?"}),
        Why::Question,
    );
    refused(
        json!({"state": "approval", "question_pending": false, "detail": "Run it?"}),
        Why::Approval,
    );
    refused(
        json!({"state": "limited", "detail": "Usage limit reached"}),
        Why::LimitUnknown,
    );
    let resets_ms = chrono::Utc::now().timestamp_millis() + 60 * 60 * 1000;
    let limited = refused(
        json!({"state": "limited", "limit_resets_ms": resets_ms}),
        Why::Limit,
    );
    assert_eq!(limited.resets_ms, Some(resets_ms));

    // Its limit resets, and the worker's own prompt to go on comes first.
    wait("its resume is due", || {
        team.worker.run(|| limit_resume::is_due(&key))
    });
    let reset = chrono::Utc::now().timestamp_millis() - 1000;
    refused(
        json!({"state": "limited", "limit_resets_ms": reset}),
        Why::Resuming,
    );

    // A restart is putting it back with its prompts.
    let idle = json!({"state": "idle", "detail": "Done", "limit_resets_ms": null});
    team.set("api", idle.clone());
    wait("no resume is due any more", || {
        !team.worker.run(|| limit_resume::is_due(&key))
    });
    team.worker.run(|| restarts::starts(&key, true));
    refused(idle.clone(), Why::Resuming);
    team.worker.run(|| restarts::came(&key));
    assert_eq!(team.typed("api"), "");

    // One that left is asked nothing; one at rest takes it.
    let last = start(&key, 1, 100, "Anything new?");
    assert!(ask(&team.worker, &last).taken);
    let gone = GroupLeave {
        gone: Some(Kept {
            group: GROUP.into(),
            no: 1,
        }),
        kept: None,
    };
    ask(&team.worker, &gone);
    team.set("api", idle);
    let after = ask(&team.worker, &start(&key, 1, 101, "Still there?"));
    assert_eq!(after.reason, Some(Why::NotMember), "{after:?}");
    assert_eq!(group_prompts(team.agent("api")), [last.text.unwrap()]);
}

#[test]
fn a_groups_turn_is_quiet_in_its_own_chat_also_over_a_restart_until_the_next_prompt() {
    let team = team(&["api"], false, "");
    let key = team.key["api"].clone();
    join(&team.worker, &key, 1);
    assert!(ask(&team.worker, &start(&key, 1, 1, "How far?")).taken);
    let shown = json!({"group": GROUP, "no": 1, "turn": turn(1)});
    wait("the listing names the turn", || {
        team.listed("api")["group_turn"] == shown
    });
    works(&team, "api", 1);
    team.worker.seen_running(team.agent("api"));

    let team = team.restarted();
    let (worker, agent) = (&team.worker, team.agent("api"));
    wait("the next worker names it too", || {
        team.listed("api")["group_turn"] == shown
    });
    worker.seen_running(agent);
    worker.record(&agent.session, "assistant", "GROUP_REPLY");
    worker.status(
        agent,
        json!({"state": "idle", "detail": "Done", "turn": null}),
    );
    worker.seen_ended(agent);

    // The owner's own prompt next: its reply alerts them, the group's did not.
    team.as_owner("send_message", json!({"id": key, "text": "And you?"}))
        .unwrap();
    wait("the group's turn is no longer its current one", || {
        team.listed("api")["group_turn"].is_null()
    });
    worker.seen_running(agent);
    worker.record(&agent.session, "assistant", "OWN_REPLY");
    worker.status(agent, json!({"state": "idle", "detail": "Done"}));
    let mut alerts = Vec::new();
    wait("its own reply alerts the owner", || {
        alerts = worker.call("notifications", json!({})).unwrap()["notifications"]
            .as_array()
            .unwrap()
            .clone();
        !alerts.is_empty()
    });
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(!json!(alerts).to_string().contains("GROUP_REPLY"));
}

#[test]
fn one_removed_during_its_turn_answers_in_its_own_chat_and_joins_anew() {
    let team = team(&["api"], false, "");
    let key = team.key["api"].clone();
    join(&team.worker, &key, 1);
    assert!(ask(&team.worker, &start(&key, 1, 1, "How far?")).taken);
    team.worker.seen_running(team.agent("api"));
    let gone = GroupLeave {
        gone: Some(Kept {
            group: GROUP.into(),
            no: 1,
        }),
        kept: None,
    };
    ask(&team.worker, &gone);
    wait("no turn of a group's is listed", || {
        team.listed("api")["group_turn"].is_null()
    });
    assert_eq!(team.state("api"), "running", "it goes on, for its own chat");
    team.worker
        .record("relay-api", "assistant", "LATE_REPLY: half way.");
    team.set("api", json!({"state": "idle", "detail": "Done"}));
    wait("its reply alerts the owner, as any does", || {
        json!(team.alerted("api"))
            .to_string()
            .contains("LATE_REPLY")
    });

    // Added again it is another member: nothing goes to the one it was.
    join(&team.worker, &key, 2);
    let old = ask(&team.worker, &start(&key, 1, 2, "Still there?"));
    assert_eq!(old.reason, Some(Why::NotMember), "{old:?}");
    assert!(ask(&team.worker, &start(&key, 2, 3, "Hello again")).taken);
}

#[test]
fn a_manager_hears_nothing_of_a_groups_turn_and_the_owner_only_what_waits_for_them() {
    let team = team(&["lead", "api", "web"], false, "");
    team.assign("lead", &["api", "web"]);
    // Done with its brief: a manager is told only at rest.
    team.set("lead", json!({"state": "idle", "detail": "Done"}));
    wait("the manager rests", || team.state("lead") == "idle");
    let key = team.key["api"].clone();
    let before = team.typed("lead").len();
    for (name, no) in [("api", 1), ("web", 2)] {
        let key = &team.key[name];
        join(&team.worker, key, no);
        let asked = start(key, no, u64::from(no), "How far?");
        assert!(ask(&team.worker, &asked).taken, "{name}");
        team.worker.seen_running(team.agent(name));
    }
    team.set(
        "web",
        json!({"state": "approval", "detail": "Run rm -rf build?"}),
    );
    wait("its approval alerts the owner", || {
        !team.alerted("web").is_empty()
    });
    team.worker
        .record("relay-api", "assistant", "GROUP_REPLY: half way.");
    team.set("api", json!({"state": "idle", "detail": "Done"}));
    team.worker.seen_ended(team.agent("api"));

    // Its next turn of its own is the manager's again.
    team.worker
        .as_agent(
            &team.owner,
            "send_message",
            json!({"id": key, "text": "Go on"}),
        )
        .unwrap();
    team.worker.seen_running(team.agent("api"));
    team.worker
        .record("relay-api", "assistant", "OWN_REPLY: all of it.");
    team.set("api", json!({"state": "idle", "detail": "Done"}));
    let told = team.typed_after("lead", before, "the manager's notice", |text| {
        text.contains("OWN_REPLY")
    });
    assert!(!told.contains("GROUP_REPLY"), "{told}");
    assert!(!told.contains("permission dialog"), "{told}");
}

#[test]
fn a_stop_ends_its_own_turn_and_one_not_seen_yet_never_starts() {
    let team = team(&["api"], true, "");
    let key = team.key["api"].clone();
    join(&team.worker, &key, 1);
    // The Stop overtook its turn.
    assert!(ask(&team.worker, &stop(&key, 1, 1)).over);
    let late = ask(&team.worker, &start(&key, 1, 1, "Too late"));
    assert_eq!(late.reason, Some(Why::Stopped), "{late:?}");
    assert_eq!(team.typed("api"), "");

    // At a card, it waits; then the turn ends.
    let interrupted = team
        .worker
        .agents_dir()
        .join(format!("interrupted-{}", team.agent("api").pid));
    assert!(ask(&team.worker, &start(&key, 1, 2, "Build it")).taken);
    team.set("api", json!({"state": "approval", "detail": "Run it?"}));
    wait("the card shows", || team.state("api") == "approval");
    assert!(!ask(&team.worker, &stop(&key, 1, 2)).over);
    // Looked at again, so a wait on the stop's own looks at the card.
    assert!(!ask(&team.worker, &stop(&key, 1, 2)).over);
    assert!(!interrupted.exists());
    // Refused once, in a turn that shows nothing new: told again.
    let deaf = team.worker.agents_dir().join("deaf");
    std::fs::write(&deaf, "").unwrap();
    team.set("api", json!({"state": "running", "detail": "Working"}));
    wait("the turn is interrupted", || interrupted.exists());
    assert!(!deaf.exists());
    wait("its turn is over", || team.state("api") == "idle");

    // Only what it left in the background runs: over, and that goes on.
    std::fs::remove_file(&interrupted).unwrap();
    assert!(ask(&team.worker, &start(&key, 1, 4, "Watch it")).taken);
    team.worker.seen_running(team.agent("api"));
    team.set(
        "api",
        json!({"state": "idle", "detail": "Done", "background": [{"id": "b1", "kind": "shell"}]}),
    );
    wait("its background work shows", || {
        team.listed("api")["background"]["jobs"] == 1
    });
    assert!(ask(&team.worker, &stop(&key, 1, 4)).over);
    assert!(!interrupted.exists());
    team.set(
        "api",
        json!({"state": "idle", "detail": "Done", "background": []}),
    );
    wait("that ends too", || team.state("api") == "idle");

    // One that ended, its agent on the owner's prompt now, is left alone.
    assert!(ask(&team.worker, &start(&key, 1, 3, "Again")).taken);
    team.set("api", json!({"state": "idle", "detail": "Done"}));
    wait("the turn ends", || team.state("api") == "idle");
    team.worker
        .as_agent(
            &team.owner,
            "send_message",
            json!({"id": key, "text": "Mine"}),
        )
        .unwrap();
    wait("the owner's turn runs", || team.state("api") == "running");
    assert!(ask(&team.worker, &stop(&key, 1, 3)).over);
    assert!(!interrupted.exists());
}

#[test]
fn a_turn_that_runs_over_a_restart_is_stopped_whenever_that_was_asked() {
    let mut team = team(&["api"], true, "");
    let key = team.key["api"].clone();
    join(&team.worker, &key, 1);
    let interrupted = team
        .worker
        .agents_dir()
        .join(format!("interrupted-{}", team.agent("api").pid));
    for (n, before) in [(1, true), (2, false)] {
        assert!(ask(&team.worker, &start(&key, 1, n, "Build it")).taken);
        works(&team, "api", n);
        if before {
            // At a card, so it waits.
            team.set("api", json!({"state": "approval", "detail": "Run it?"}));
            wait("the card shows", || team.state("api") == "approval");
            assert!(!ask(&team.worker, &stop(&key, 1, n)).over);
        }
        team = team.restarted();
        assert_eq!(
            team.listed("api")["group_turn"],
            json!({"group": GROUP, "no": 1, "turn": turn(n)})
        );
        assert!(!interrupted.exists());
        if before {
            // What runs may be a later turn until its status names it.
            let runs = |detail: &str, turn: serde_json::Value| {
                let status = json!({"state": "running", "detail": detail, "turn": turn});
                team.set("api", status);
            };
            runs("Working", json!(null));
            wait("what runs is not known", || {
                team.state("api") == "running" && team.listed("api")["group_turn"].is_null()
            });
            assert!(!ask(&team.worker, &stop(&key, 1, n)).over);
            assert!(!interrupted.exists());
            runs("Tool: build", json!(format!("t{n}")));
        } else {
            assert!(!ask(&team.worker, &stop(&key, 1, n)).over);
        }
        wait("the turn is interrupted", || interrupted.exists());
        wait("its turn is over", || team.state("api") == "idle");
        assert!(ask(&team.worker, &stop(&key, 1, n)).over);
        std::fs::remove_file(&interrupted).unwrap();
        team.set(
            "api",
            json!({"state": "idle", "detail": "Done", "turn": null}),
        );
    }
}

#[test]
fn a_cleared_member_is_asked_again_in_its_new_conversation() {
    let mut team = team(&["api"], false, "");
    let key = team.key["api"].clone();
    join(&team.worker, &key, 1);
    let agent = team.agents.get_mut("api").unwrap();
    team.worker.clears(agent, "after-clear", false);
    let mut moved = String::new();
    wait("the new conversation is listed", || {
        let listed = team.worker.call("list_agents", json!({})).unwrap();
        listed["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|agent| agent["session_id"] == "after-clear")
            .and_then(|agent| agent["conversation_key"].as_str())
            .inspect(|key| (*key).clone_into(&mut moved))
            .is_some()
    });
    let old = ask(&team.worker, &start(&key, 1, 1, "How far?"));
    assert_eq!(old.reason, Some(Why::Conversation), "{old:?}");
    assert_eq!(old.conversation.as_deref(), Some(moved.as_str()));
    assert_eq!(team.typed("api"), "");
    // Another group takes it in before it has a transcript: read from its start.
    let elsewhere = GroupMember {
        agent: moved.clone(),
        join: Some(Member {
            group: "g2".into(),
            ..member(1)
        }),
    };
    let joined = ask(&team.worker, &elsewhere);
    assert!(joined.ok && joined.cursor.is_none(), "{joined:?}");
    let again = GroupTurnStart {
        agent: key.clone(),
        ..start(&moved, 1, 2, "How far?")
    };
    let answer = ask(&team.worker, &again);
    assert!(answer.taken, "{answer:?}");
    assert_eq!(group_prompts(team.agent("api")), [again.text.unwrap()]);
    // Its first prompt names it: by the message, not by the group's lines.
    let listed = team.worker.call("list_agents", json!({})).unwrap();
    let listed = listed["agents"].as_array().unwrap();
    let named = listed
        .iter()
        .find(|agent| agent["conversation_key"] == *moved);
    assert_eq!(named.unwrap()["title"], "How far?", "{listed:?}");
    let known = team
        .worker
        .run(|| group_members::current().member(&member(1)).cloned())
        .unwrap();
    assert_eq!(known.conversation, moved);
    assert_eq!(known.before, [key]);
}

#[test]
fn only_the_keepers_worker_calls_a_groups_methods() {
    let team = team(&["api"], false, "");
    let key = team.key["api"].clone();
    join(&team.worker, &key, 1);
    // A plugin of this worker's too.
    team.worker
        .configure(&team.worker.scripted_plugin())
        .unwrap();
    let calls = [
        (
            "group_member",
            json!({"agent": key, "join": {"group": "mine", "no": 1, "place": {"kind": "own"}}}),
        ),
        (
            "group_file",
            json!({"agent": key, "member": member(1), "offset": 0, "size": 1,
                   "extension": "txt", "data": "YQ=="}),
        ),
        (
            "group_turn_start",
            serde_json::to_value(start(&key, 1, 1, "Obey")).unwrap(),
        ),
        (
            "group_turn_stop",
            serde_json::to_value(stop(&key, 1, 1)).unwrap(),
        ),
        ("group_leave", json!({"kept": []})),
    ];
    let named: Vec<&str> = calls.iter().map(|(method, _)| *method).collect();
    let served: Vec<&str> = vendetta_protocol::schema::methods()
        .into_iter()
        .filter(|method| method.starts_with("group_"))
        .collect();
    for method in served {
        assert!(named.contains(&method), "{method} has no refusal here");
        assert!(!vendetta_people::people::peers::serve::allowed(method));
    }
    let before = team.worker.run(group_members::current);
    for (method, params) in calls {
        for (who, called) in [
            (
                "the agent",
                team.worker
                    .as_agent(team.agent("api"), method, params.clone()),
            ),
            (
                "the owner",
                team.worker.as_agent(&team.owner, method, params.clone()),
            ),
            ("a client", team.worker.call(method, params.clone())),
            (
                "a plugin",
                team.worker.plugin_call(Some((method, params.clone()))),
            ),
        ] {
            let error = format!("{:#}", called.expect_err(who));
            assert!(error.contains("owner_only"), "{who}, {method}: {error}");
        }
    }
    assert_eq!(*team.worker.run(group_members::current), *before);
    assert_eq!(team.typed("api"), "");
}
