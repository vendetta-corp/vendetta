//! A member's update for a manager on another worker that is off: kept
//! without a word of it, through a restart of either worker, and told once; the
//! owner is alerted of one no manager can be told of any more.

use super::*;
use crate::world::Agent;
use vendetta_protocol::Topic;

/// `worker`'s own agent in session `name`, called that: it, and its
/// conversation's key.
fn agent(worker: &Worker, name: &str) -> (Agent, String) {
    let folder = worker.0.dir.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let agent = worker.0.start_agent(&folder, name);
    let key = wait(
        || format!("{name} is listed"),
        || {
            worker.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|listed| listed["pid"] == agent.pid && listed["session_id"] != "")
                .and_then(|listed| listed["conversation_key"].as_str().map(str::to_owned))
        },
    );
    worker.owner(
        "rename_agent",
        json!({"conversation_key": key, "name": name}),
    );
    (agent, key)
}

/// `agent`'s turn on `worker`, ending with `text`.
fn turn(worker: &Worker, agent: &Agent, text: &str) {
    worker
        .0
        .status(agent, json!({"state": "running", "detail": "Working"}));
    worker.0.seen_running(agent);
    worker.0.reply(agent, text);
    worker
        .0
        .status(agent, json!({"state": "idle", "detail": "Done"}));
}

/// What `worker` keeps for managers out of reach, as its file has it.
fn kept(worker: &Worker) -> String {
    std::fs::read_to_string(worker.state().join("updates.json")).unwrap_or_default()
}

fn events(kept: &str) -> usize {
    let lists: Vec<Value> = serde_json::from_str(kept).unwrap_or_default();
    lists
        .iter()
        .filter_map(|update| update["events"].as_array())
        .map(Vec::len)
        .sum()
}

fn alerts(worker: &Worker) -> usize {
    let listed = worker.call("notifications", json!({}));
    let alerts = listed["notifications"].as_array().unwrap();
    alerts
        .iter()
        .filter(|alert| alert["agent"] == "member")
        .count()
}

/// Worker A's muted member, whose manager runs on worker B.
struct Pair {
    coordinator: Coordinator,
    a: Worker,
    b: Worker,
    b_id: String,
    lead: Agent,
    manager: String,
    member: Agent,
    /// The member's conversation.
    own: String,
}

fn pair() -> Pair {
    timers(&[
        ("COORDINATOR_POLL", "100"),
        ("AGENT_SCAN", "100"),
        ("RELAY_WINDOW", "200"),
        ("RELAY_AGAIN", "200"),
        ("ALERTS_GO_OUT", "100"),
        ("ALERT_REPEAT", "100"),
        ("ALERT_HOLD", "100"),
    ]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let (lead, conversation) = agent(&b, "lead");
    // The fixture harness is served once per process, in the first worker that
    // reads it: whichever that is, it finds A's transcripts.
    let home = a.0.agents_dir().join("fixture-home");
    b.0.instance.set_var("FIXTURE_AGENT_DIR", home);
    let manager = vendetta_protocol::worker_key(&b_id, &conversation).unwrap();
    let (member, own) = agent(&a, "member");
    wait(
        || "A lists B's agent".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .any(|listed| listed["conversation_key"] == manager.as_str())
                .then_some(())
        },
    );
    a.owner(
        "assign_agents",
        json!({"manager": manager, "members": [own]}),
    );
    a.owner("mute_agents", json!({"agents": [own], "muted": true}));
    Pair {
        coordinator,
        a,
        b,
        b_id,
        lead,
        manager,
        member,
        own,
    }
}

/// Waits until `worker` keeps `count` events.
fn keeps(worker: &Worker, count: usize) {
    wait(
        || format!("it keeps {count} events: {}", kept(worker)),
        || (events(&kept(worker)) == count).then_some(()),
    );
}

/// The owner may give the member to another while its manager's worker is off,
/// this worker restarted or not: what it does is its former manager's no more.
#[test]
fn a_manager_the_member_left_meanwhile_is_told_nothing() {
    let Pair {
        coordinator: _coordinator,
        a,
        b,
        lead,
        member,
        own,
        ..
    } = pair();
    b.0.stop_now().unwrap();
    turn(&a, &member, "REPLY_LEFT");
    keeps(&a, 1);
    a.0.seen_told(&member);
    let a = a.restart();
    let _listener = a.0.subscribed(&[Topic::Notifications]);
    wait(
        || "A heard its coordinator's teams".into(),
        || a.try_owner("release_agents", json!({"agents": [own]})).ok(),
    );
    let b = b.restart();
    wait(
        || format!("the owner hears instead: {}", kept(&a)),
        || (alerts(&a) == 1).then_some(()),
    );
    keeps(&a, 0);
    // What happens later reaches the owner alone too, once unmuted, and the first no second time.
    a.owner("mute_agents", json!({"agents": [own], "muted": false}));
    turn(&a, &member, "REPLY_AFTER");
    wait(
        || "the owner hears of the later turn".into(),
        || (alerts(&a) == 2).then_some(()),
    );
    drop(b);
    let heard = lead.received().join("\n");
    assert!(!heard.contains("REPLY_"), "{heard}");
}

/// It ran out while its own worker was off. The plugin that pushes alerts
/// listens only a while after the start, and the worker may stop before that.
#[test]
fn what_ran_out_while_its_worker_was_off_is_alerted_once_somebody_listens() {
    let pair = pair();
    pair.b.0.stop_now().unwrap();
    turn(&pair.a, &pair.member, "REPLY_RAN_OUT");
    keeps(&pair.a, 1);
    pair.a.0.seen_told(&pair.member);
    let mut a = pair.a;
    a.0.stop_now().unwrap();
    // A day passes.
    let mut waits: Value = serde_json::from_str(&kept(&a)).unwrap();
    let kept_ms = &mut waits[0]["events"][0]["kept_ms"];
    *kept_ms = json!(kept_ms.as_i64().unwrap() - 24 * 60 * 60 * 1000);
    std::fs::write(a.state().join("updates.json"), waits.to_string()).unwrap();
    let owed = |worker: &Worker| kept(worker).contains("\"manager\":\"\"");
    for _ in 0..2 {
        a = a.restart();
        wait(
            || format!("it is kept for the owner: {}", kept(&a)),
            || owed(&a).then_some(()),
        );
        a.0.linked_to(&pair.coordinator.world, "a");
        assert!(owed(&a) && events(&kept(&a)) == 1, "{}", kept(&a));
    }
    let _listener = a.0.subscribed(&[Topic::Notifications]);
    wait(
        || format!("the owner hears: {}", kept(&a)),
        || (alerts(&a) == 1).then_some(()),
    );
    keeps(&a, 0);
}

#[test]
fn an_update_waits_for_its_managers_worker_and_is_told_once() {
    let Pair {
        coordinator,
        a,
        b,
        b_id,
        lead,
        manager,
        member,
        ..
    } = pair();
    let listener = a.0.subscribed(&[Topic::Notifications]);
    let heard = |text: &str| lead.received().join("\n").matches(text).count();
    let told = |text: &str| {
        wait(
            || {
                format!(
                    "the manager hears {text}: {}\n{}",
                    kept(&a),
                    lead.received().join("\n")
                )
            },
            || (heard(text) > 0).then_some(()),
        );
    };
    turn(&a, &member, "REPLY_LINKED");
    told("REPLY_LINKED");

    // B is off: A keeps the update, no word of it on disk, and alerts nobody.
    b.0.stop_now().unwrap();
    turn(&a, &member, "REPLY_WAITS");
    keeps(&a, 1);
    a.0.seen_told(&member);
    // A restarts; what happens then joins what waits.
    drop(listener);
    let a = a.restart();
    let _listener = a.0.subscribed(&[Topic::Notifications]);
    turn(&a, &member, "REPLY_LATER");
    let waiting = wait(
        || format!("A keeps both: {}", kept(&a)),
        || Some(kept(&a)).filter(|kept| events(kept) == 2),
    );
    assert!(!waiting.contains("REPLY"), "{waiting}");
    assert!(!waiting.contains("\"member\":\"member\""), "{waiting}");
    assert_eq!(alerts(&a), 0);
    assert_eq!((heard("REPLY_WAITS"), heard("REPLY_LATER")), (0, 0));

    // B is back: its manager hears both, with their words, once.
    let b = b.restart();
    for text in ["REPLY_WAITS", "REPLY_LATER"] {
        wait(
            || format!("the manager hears {text}: {}", kept(&a)),
            || (heard(text) > 0).then_some(()),
        );
    }
    keeps(&a, 0);
    for text in ["REPLY_LINKED", "REPLY_WAITS", "REPLY_LATER"] {
        assert_eq!(heard(text), 1, "{text}: {}", lead.received().join("\n"));
    }
    assert_eq!(alerts(&a), 0);

    // Asked again after its own restart, B tells its manager nothing twice.
    let asker = StandIn::join(&coordinator, "asker").link(&coordinator, refuse_all());
    let update = json!({"key": manager, "method": "team_update", "request_id": "once",
        "params": {"manager": manager, "text": "ASKED_TWICE", "update": true,
                   "name": "Team update"}});
    let first = asker.call("fleet_call", update.clone()).unwrap();
    assert!(first["refused"].is_null(), "{first}");
    let b = b.restart();
    let again = wait(
        || "B answers again".into(),
        || asker.call("fleet_call", update.clone()).ok(),
    );
    assert_eq!(again, first);
    assert_eq!(heard("ASKED_TWICE"), 1);

    // The manager does not run. Its worker just started, so it may yet, and
    // the update waits; later its worker says so, and the owner hears.
    lead.kill();
    wait(
        || "B lists its manager no more".into(),
        || {
            b.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .all(|listed| listed["session_id"] != "lead")
                .then_some(())
        },
    );
    let mut early = update;
    early["request_id"] = "early".into();
    let starting = asker.call("fleet_call", early.clone()).unwrap_err();
    let starting = format!("{starting:#}");
    assert!(starting.starts_with("worker_starting: "), "{starting}");
    turn(&a, &member, "REPLY_ENDED");
    keeps(&a, 1);
    assert_eq!(alerts(&a), 0);
    b.0.instance.set_var("VENDETTA_TEST_MANAGERS_START_MS", "0");
    let ended = asker.call("fleet_call", early).unwrap();
    assert!(ended["refused"].is_string(), "{ended}");
    wait(
        || "the owner hears of the update no manager took".into(),
        || (alerts(&a) == 1).then_some(()),
    );

    // Its worker is off, then removed: the update waits, and the owner hears.
    b.0.stop_now().unwrap();
    turn(&a, &member, "REPLY_REMOVED");
    keeps(&a, 1);
    assert_eq!(alerts(&a), 1);
    coordinator.call("coordinator_remove", json!({"id": b_id}));
    wait(
        || format!("the owner hears of the removed worker's: {}", kept(&a)),
        || (alerts(&a) == 2).then_some(()),
    );
    assert_eq!(events(&kept(&a)), 0);
}
