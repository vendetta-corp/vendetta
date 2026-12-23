//! A group of a sandbox's agents, its keeper a script in the host's own
//! process (docs/protocol.md, "Group members"): the host says which place the
//! sandbox is and who reads it, the sandbox's own worker keeps the turns, and
//! what the host no longer holds ends there too.

use super::{
    group_members::{ask, prompt, turn},
    sandbox::Host,
    *,
};
use vendetta_agents::agents::group_members;
use vendetta_people::people::{
    peers::shares::{self, Share},
    sandboxes::cli::Command,
};
use vendetta_protocol::rpc::groups::*;

const NAME: &str = "demo";

fn asked(host: &Host, agent: &str, join: Option<(&Place, u32)>) -> MemberState {
    ask(
        &host.worker,
        &GroupMember {
            agent: agent.into(),
            join: join.map(|(place, no)| Member {
                group: "g1".into(),
                no,
                place: place.clone(),
            }),
        },
    )
}

/// The members sandbox [`NAME`]'s own worker holds.
fn held(host: &Host) -> Vec<u32> {
    host.inside(NAME)
        .run(group_members::current)
        .members
        .iter()
        .map(|member| member.no)
        .collect()
}

/// An agent of the sandbox at rest, once the host lists it.
fn agent(host: &Host) -> Value {
    let repo = &host.repos[NAME];
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": repo}),
        )
        .unwrap();
    let mut found = Value::Null;
    wait("the sandbox's agent idle", || {
        found = host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["state"] == "idle" && agent["session_id"] != "")
            .unwrap_or_default();
        !found.is_null()
    });
    found
}

#[test]
fn a_sandbox_is_a_place_whose_agents_take_turns_inside_until_it_is_made_again() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "100")],
    );
    host.create(NAME);
    let inside = agent(&host);
    let key = inside["conversation_key"].as_str().unwrap();
    let world = host.home(NAME).join(".local/state/world");
    std::fs::write(world.join("records"), "").unwrap();

    let seen = asked(&host, key, None);
    assert!(seen.ok, "{seen:?}");
    let place = seen.place.unwrap();
    assert!(
        matches!(&place, Place::Sandbox { worker: None, name, created_ms } if name == NAME && *created_ms > 0),
        "{place:?}"
    );
    // Its agents and the host's own are never in one group.
    let own = host.worker.start_agent(&host.repos[NAME], "host-agent");
    let mut own_key = String::new();
    wait("the host's agent is listed", || {
        let listed = host.worker.call("list_agents", json!({})).unwrap();
        listed["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["session_id"] == own.session)
            .and_then(|agent| agent["conversation_key"].as_str())
            .inspect(|key| (*key).clone_into(&mut own_key))
            .is_some()
    });
    for (agent, place) in [(key, &Place::Own {}), (own_key.as_str(), &place)] {
        let refused = asked(&host, agent, Some((place, 9)));
        assert!(!refused.ok, "{refused:?}");
        assert_eq!(refused.reason, Some(Why::Place), "{refused:?}");
    }
    assert!(held(&host).is_empty());

    let joined = asked(&host, key, Some((&place, 1)));
    assert!(joined.ok, "{joined:?}");
    assert_eq!(held(&host), [1]);
    let start = |agent: &str, n: u64, place: &Place| GroupTurnStart {
        agent: agent.into(),
        member: Member {
            group: "g1".into(),
            no: 1,
            place: place.clone(),
        },
        turn: turn(n),
        conversation: joined.conversation.clone(),
        text: Some(prompt(n, "How far?")),
        files: Vec::new(),
        resume: None,
    };
    let taken = ask(&host.worker, &start(key, 1, &place));
    assert!(taken.taken, "{taken:?}");
    assert!(taken.standing.shared_with.is_empty());
    wait("the host lists the turn", || {
        host.agents(NAME)
            .iter()
            .any(|agent| agent["group_turn"]["turn"] == turn(1).as_str())
    });
    let typed = world.join(format!("input-{}.log", inside["sandbox"]["pid"]));
    assert_eq!(
        std::fs::read_to_string(&typed)
            .unwrap()
            .matches(&turn(1))
            .count(),
        3,
        "its first line, its message and its end, once"
    );

    // Who reads the project comes and goes with its shares.
    host.worker
        .run(|| {
            shares::update(|store| {
                store.add(Share {
                    id: "s-1".into(),
                    project: NAME.into(),
                    person: "ana".into(),
                    created_ms: 1,
                })
            })
        })
        .unwrap();
    assert_eq!(asked(&host, key, None).standing.shared_with, ["ana"]);
    host.worker
        .run(|| shares::update(|store| Ok(store.retain(|_| false))))
        .unwrap();
    assert!(asked(&host, key, None).standing.shared_with.is_empty());

    // One that leaves on the host leaves in the sandbox too.
    let leave = |no| GroupLeave {
        gone: Some(Kept {
            group: "g1".into(),
            no,
        }),
        kept: None,
    };
    ask(&host.worker, &leave(1));
    wait("the sandbox's worker holds no member", || {
        held(&host).is_empty()
    });

    // On another image, it is the same place; purged, another under its name.
    host.sandbox(Command::Recreate {
        name: NAME.into(),
        stop: true,
        person: None,
    })
    .unwrap();
    host.wait_state(NAME, "running");
    let again = asked(&host, key, Some((&place, 1)));
    assert_eq!(again.place, Some(place.clone()), "{again:?}");
    host.sandbox(Command::Remove {
        name: NAME.into(),
        purge: true,
        force: true,
    })
    .unwrap();
    host.create(NAME);
    let other = agent(&host);
    let other = other["conversation_key"].as_str().unwrap();
    let new = asked(&host, other, None).place.unwrap();
    assert!(new != place, "{new:?}");
    for agent in [key, other] {
        let refused = ask(
            &host.worker,
            &start(agent, if agent == key { 2 } else { 3 }, &place),
        );
        assert_eq!(refused.reason, Some(Why::Place), "{refused:?}");
    }
}
