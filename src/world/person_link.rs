//! A person's prompt to an agent shared with them, cut off on its way from
//! the sharer's worker to the sandbox: uncertain on a connection that stays,
//! and asked again under its request ID, on any of their connections, it
//! runs once, its result theirs alone also after the agent ended. The
//! sharer's own request of the same ID is another.

use super::people::{Linked, registry};
use super::sandbox::{Host, PREFIX};
use super::*;
use vendetta_people::people::peers::shares;

const NAME: &str = "demo";

/// The shared agent's handle on a person's connection.
fn listed(person: &mut Linked) -> Value {
    let mut id = Value::Null;
    wait("the shared agent listed", || {
        let agents = person.call("list_agents", json!({})).unwrap();
        id = agents["agents"][0]["id"].clone();
        id.is_string()
    });
    id
}

#[test]
fn a_persons_prompt_cut_off_on_its_way_is_uncertain_and_asked_again_runs_once() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "100")],
    );
    registry(
        &host.worker.run(vendetta_protocol_rt::state_directory),
        &[("ana", "Ana"), ("eve", "Eve")],
    );
    host.create(NAME);
    for person in ["ana", "eve"] {
        host.worker
            .run(|| {
                shares::update(|shares| {
                    shares.add(shares::Share {
                        id: shares::new_id()?,
                        project: NAME.into(),
                        person: person.into(),
                        created_ms: 1,
                    })
                })
            })
            .unwrap();
    }
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    let mut agent = Value::Null;
    wait("the sandbox agent idle", || {
        agent = host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["state"] == "idle")
            .unwrap_or(Value::Null);
        !agent.is_null()
    });
    let log = host.home(NAME).join(format!(
        ".local/state/world/input-{}.log",
        agent["sandbox"]["pid"]
    ));
    let took = |text: &str| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .matches(text)
            .count()
    };
    let container = format!("{PREFIX}{NAME}");
    // The link ends once the call was written to it, before it arrived.
    let cut_off = |person: &mut Linked, ask: Value| {
        host.boxes.freeze_at(&container, "send_message");
        let answer = std::thread::scope(|scope| {
            let asked = scope.spawn(|| person.answer("send_message", ask));
            wait("the prompt on its way", || {
                host.boxes.reporter_count(&container).1 == 1
            });
            host.boxes.end_reporters(&container);
            asked.join().unwrap()
        });
        assert_eq!(answer["uncertain"], true, "{answer}");
    };
    // It arrives all the same: what the link passes on for ana.
    let inside = host.inside(NAME);
    let here = inside.call("list_agents", json!({})).unwrap()["agents"][0]["id"].clone();
    let arrives = |mut ask: Value| {
        let id = ask["request_id"].as_str().unwrap();
        ask["request_id"] = json!(vendetta_protocol_rt::scoped_request_id("person:ana", id));
        ask["id"] = here.clone();
        let sent = inside.call("send_message", ask).unwrap();
        assert_eq!(sent["submitted"], true, "{sent}");
    };

    let mut ana = Linked::to_admin(&host.worker, "ana", "ana");
    let ask = json!({"id": listed(&mut ana), "text": "from ana", "request_id": "turn-1"});
    cut_off(&mut ana, ask.clone());
    let mut sent = Value::Null;
    wait("the prompt's result once the link is back", || {
        sent = ana.answer("send_message", ask.clone());
        sent["result"]["submitted"] == true
    });
    arrives(ask.clone());

    // On another connection of theirs: the same result, and nothing runs.
    let mut other = Linked::to_admin(&host.worker, "ana", "ana");
    let mut again = ask;
    again["id"] = listed(&mut other);
    let answered = other.answer("send_message", again);
    assert_eq!(answered["result"]["submitted"], true, "{answered}");

    // The sharer's own request of that ID is theirs.
    let own = json!({"id": agent["id"], "text": "from the owner",
                     "request_id": "turn-1"});
    let submitted = host.worker.call("send_message", own).unwrap();
    assert_eq!(submitted["submitted"], true, "{submitted}");
    wait("the agent to take both", || took("from the owner") > 0);
    assert_eq!((took("from ana"), took("from the owner")), (1, 1));

    // Cut off once more; it arrives, and the agent ends before they ask again.
    let mut eve = Linked::to_admin(&host.worker, "eve", "eve");
    let ask = |id: Value| json!({"id": id, "text": "the last one", "request_id": "turn-2"});
    let (anas, others, eves) = (listed(&mut ana), listed(&mut other), listed(&mut eve));
    cut_off(&mut ana, ask(anas.clone()));
    arrives(ask(anas.clone()));
    wait("the agent to take it", || took("the last one") > 0);
    inside.call("close_agent", json!({"id": here})).unwrap();
    wait("the agent gone", || host.agents(NAME).is_empty());
    let mut sent = Value::Null;
    wait("its result though the agent ended", || {
        sent = ana.answer("send_message", ask(anas.clone()));
        sent["result"]["submitted"] == true
    });
    let answered = other.answer("send_message", ask(others));
    assert_eq!(answered["result"]["submitted"], true, "{answered}");
    let refused = eve.answer("send_message", ask(eves));
    let why = refused["error"].as_str().unwrap_or_default();
    assert!(why.starts_with("share_none"), "{refused}");
    assert_ne!(refused["uncertain"], true, "{refused}");
    assert_eq!(took("the last one"), 1);

    // Their share ended: not even their own result, and no word that nothing ran.
    host.worker
        .run(|| {
            shares::update(|shares| {
                shares.retain(|share| share.person != "ana");
                Ok(())
            })
        })
        .unwrap();
    let ended = ana.answer("send_message", ask(anas));
    let why = ended["error"].as_str().unwrap_or_default();
    assert!(why.contains("share_revoked"), "{ended}");
    assert_eq!(ended["uncertain"], true, "{ended}");
}
