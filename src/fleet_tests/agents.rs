//! Live agents told to the coordinator as they change, and listed from there.

use super::*;
use vendetta_base::link::agents::{Teller, Told};
use vendetta_protocol::Event;

/// What `asks` is given of `lab`'s agents.
fn listed(asks: &Linked, lab: &StandIn) -> Value {
    let listing = json!({"method": "list_agents", "params": {}});
    let listed = asks.call("fleet_list", listing).unwrap();
    let workers = listed["workers"].as_array().unwrap().iter();
    let mut one = workers.filter(|one| one["id"] == lab.id).cloned();
    one.next_back().unwrap_or(Value::Null)
}

/// Each agent's title, once they are `titles`.
fn lists(asks: &Linked, lab: &StandIn, titles: &[&str]) -> Vec<Value> {
    wait(
        || format!("{titles:?}: {}", listed(asks, lab)),
        || {
            let agents = listed(asks, lab)["result"]["agents"].as_array()?.clone();
            let now: Vec<_> = agents.iter().map(|agent| agent["title"].clone()).collect();
            (now == titles).then_some(agents)
        },
    )
}

fn own(name: &str) -> String {
    vendetta_protocol::conversation_key("boot", "claude", 7, "11", name)
}

fn agent(name: &str, title: &str) -> Value {
    let process = own(name);
    json!({"id": "its own", "process_key": process, "conversation_key": process, "title": title})
}

fn tell_line(link: &Linked, told: Option<Told>) {
    let line = Line::Other(Own::Agents(told.unwrap()));
    link.instance.run(|| link.link.send(&line)).unwrap();
}

/// How often it was asked for its whole list.
fn asked_again(link: &Linked) -> usize {
    let heard = link.heard.0.lock().unwrap();
    let again = heard.iter().filter(|own| **own == Own::AgentsAgain {});
    again.count()
}

#[test]
fn the_fleets_agents_are_listed_from_what_each_worker_told() {
    let coordinator = Coordinator::start("");
    let lab = StandIn::join(&coordinator, "lab");
    let asker = StandIn::join(&coordinator, "asker");
    let asks = asker.link(&coordinator, refuse_all());
    // Its list is never asked for.
    let silent: Answer = Arc::new(|method, _| panic!("asked {method}"));
    let link = lab.link_telling(&coordinator, silent.clone(), false);
    let none = listed(&asks, &lab);
    assert!(
        none["error"].as_str().unwrap().contains("not listed"),
        "{none}"
    );

    let news = || {
        let events = asks.events.lock().unwrap();
        let news = events.iter().filter(|event| **event == Event::Agents);
        news.count()
    };
    let mut teller = Teller::default();
    let two = json!([agent("p1", "one"), agent("p2", "two")]);
    tell_line(&link, teller.line(&two, false));
    let agents = lists(&asks, &lab, &["one", "two"]);
    let wrapped = vendetta_protocol::worker_key(&lab.id, &own("p1")).unwrap();
    assert_eq!(agents[0]["process_key"], wrapped);
    assert_eq!(agents[0]["id"], "", "a handle is its own connection's");

    // The minute's sum is no news, a change is.
    let before = news();
    tell_line(&link, teller.line(&two, true));
    let next = json!([agent("p2", "2"), agent("p3", "three")]);
    tell_line(&link, teller.line(&next, true));
    lists(&asks, &lab, &["2", "three"]);
    wait(|| "no event".into(), || (news() > before).then_some(()));
    // Heard after every event before it.
    listed(&asks, &lab);
    assert_eq!((news(), asked_again(&link)), (before + 1, 0));

    // A line is lost: it is asked for the whole list, and listed as it was.
    teller.line(&json!([agent("p2", "lost")]), false).unwrap();
    tell_line(&link, teller.line(&json!([agent("p2", "after")]), false));
    wait(
        || "it is not asked again".into(),
        || (asked_again(&link) == 1).then_some(()),
    );
    lists(&asks, &lab, &["2", "three"]);
    teller.again();
    tell_line(&link, teller.line(&json!([agent("p2", "after")]), false));
    lists(&asks, &lab, &["after"]);
    // So is one that sums to something else.
    let mut wrong = teller.line(&json!([agent("p2", "after")]), true).unwrap();
    wrong.sum = wrong.sum.map(|sum| sum ^ 1);
    tell_line(&link, Some(wrong));
    wait(
        || "it is not asked again".into(),
        || (asked_again(&link) == 2).then_some(()),
    );

    // Gone with its link, and listed anew over the next.
    link.close();
    wait(
        || "it is listed".into(),
        || listed(&asks, &lab).is_null().then_some(()),
    );
    let link = lab.link_telling(&coordinator, silent, false);
    tell_line(&link, Teller::default().line(&two, false));
    lists(&asks, &lab, &["one", "two"]);
}

#[test]
fn a_burst_of_changes_is_told_together() {
    const GATHER: Duration = Duration::from_millis(100);
    timers(&[("AGENTS_GATHER", "100")]);
    let coordinator = Coordinator::start("");
    let lab = StandIn::join(&coordinator, "lab");
    let asker = StandIn::join(&coordinator, "asker");
    let asks = asker.link(&coordinator, refuse_all());
    let at = Arc::new(AtomicUsize::new(0));
    let link = lab.link(&coordinator, {
        let at = at.clone();
        Arc::new(move |_, _| {
            let title = at.load(Ordering::SeqCst).to_string();
            Ok(json!({"agents": [agent("p1", &title)]}))
        })
    });
    lists(&asks, &lab, &["0"]);
    let (began, before) = (Instant::now(), link.looked.load(Ordering::SeqCst));
    wait(
        || "it is not looked at".into(),
        || {
            at.fetch_add(1, Ordering::SeqCst);
            link.wake.look();
            (link.looked.load(Ordering::SeqCst) >= before + 5).then_some(())
        },
    );
    assert!(began.elapsed() >= GATHER * 4, "{:?}", began.elapsed());
    let last = at.load(Ordering::SeqCst).to_string();
    link.wake.look();
    lists(&asks, &lab, &[&last]);
}

/// Its link is up, and its own list fails: what it told last is not shown as
/// if it were so now.
#[test]
fn a_worker_that_cannot_read_its_agents_is_said_to_after_a_while() {
    timers(&[
        ("AGENTS_QUIET", "1000"),
        ("AGENTS_LOOK", "50"),
        ("AGENTS_SUM", "50"),
        ("COORDINATOR_POLL", "50"),
    ]);
    let coordinator = Coordinator::start("");
    let lab = StandIn::join(&coordinator, "lab");
    let asker = StandIn::join(&coordinator, "asker");
    let asks = asker.link(&coordinator, refuse_all());
    let fails = Arc::new(AtomicBool::new(false));
    let _link = lab.link(&coordinator, {
        let fails = fails.clone();
        Arc::new(move |_, _| {
            anyhow::ensure!(!fails.load(Ordering::SeqCst), "tmux does not answer");
            Ok(json!({"agents": [agent("p1", "running")]}))
        })
    });
    lists(&asks, &lab, &["running"]);
    let news = || {
        let events = asks.events.lock().unwrap();
        let news = events.iter().filter(|event| **event == Event::Agents);
        news.count()
    };
    let before = news();
    fails.store(true, Ordering::SeqCst);
    let said = wait(
        || "it is still listed".into(),
        || listed(&asks, &lab)["error"].as_str().map(str::to_owned),
    );
    assert!(said.contains("told nothing"), "{said}");
    wait(|| "no event".into(), || (news() > before).then_some(()));
    // Read again, the same list is news.
    fails.store(false, Ordering::SeqCst);
    lists(&asks, &lab, &["running"]);
    wait(|| "no event".into(), || (news() > before + 1).then_some(()));
}

/// Another worker's agents and history entries read as the typed listings
/// plugins deserialize, with no `early_keys: null` added when they have none.
#[test]
fn another_workers_listings_read_as_typed_protocol_answers() {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
    ]);
    let coordinator = Coordinator::start("");
    let a = Worker::with_tmux("a", None, |_| String::new());
    let b = Worker::with_tmux("b", None, |_| String::new());
    let b_id = b.join(&coordinator, "b");
    let _a_id = a.join(&coordinator, "a");

    let cwd = b.0.dir.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    b.owner("create_agent", json!({"provider": "fixture", "cwd": cwd}));

    let raw_agents = wait(
        || format!("A lists B's agent: {}", a.call("list_agents", json!({}))),
        || {
            let listed = a.call("list_agents", json!({}));
            let has_b = listed["agents"]
                .as_array()?
                .iter()
                .any(|entry| entry["worker"]["id"] == b_id);
            has_b.then_some(listed)
        },
    );
    let raw_history = wait(
        || format!("A lists B's history: {}", a.call("list_history", json!({}))),
        || {
            let listed = a.call("list_history", json!({}));
            let has_b = listed["entries"]
                .as_array()?
                .iter()
                .any(|entry| entry["worker"]["id"] == b_id);
            has_b.then_some(listed)
        },
    );

    for entry in raw_agents["agents"].as_array().unwrap() {
        serde_json::from_value::<vendetta_protocol::AgentInfo>(entry.clone())
            .unwrap_or_else(|err| panic!("AgentInfo failed to deserialize: {err}\n{entry}"));
    }
    let typed_agents: vendetta_protocol::rpc::agents::AgentList =
        serde_json::from_value(raw_agents.clone()).unwrap();
    assert!(
        typed_agents
            .agents
            .iter()
            .any(|agent| agent.worker.as_ref().is_some_and(|w| w.id == b_id)),
        "other worker's agent missing from typed AgentList: {raw_agents}"
    );

    let typed_history: vendetta_protocol::rpc::agents::HistoryList =
        serde_json::from_value(raw_history.clone()).unwrap_or_else(|err| {
            panic!("HistoryList failed to deserialize: {err}\n{raw_history}")
        });
    assert!(
        typed_history
            .entries
            .iter()
            .any(|entry| entry.worker.as_ref().is_some_and(|w| w.id == b_id)),
        "other worker's history entry missing from typed HistoryList: {raw_history}"
    );
}
