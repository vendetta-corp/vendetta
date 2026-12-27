//! A link to another worker's agent, as that worker, this one, and one
//! written before links read the same everywhere name it.

use super::*;
use vendetta_protocol::reference::{conversation_hash, key_hash, link};

#[test]
fn a_link_written_on_another_worker_names_its_agent_here() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    let _agent = b.0.start_agent(&b.0.dir, "linked");
    let named = |worker: &Worker, other: bool| {
        worker.call("list_agents", json!({}))["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["session_id"] != "" && agent["worker"].is_object() == other)
            .map(|agent| agent["conversation_key"].as_str().unwrap().to_owned())
    };
    let there = wait(|| "B names its agent".into(), || named(&b, false));
    let here = wait(|| "A lists B's agent".into(), || named(&a, true));
    assert_ne!(there, here);
    assert_eq!(conversation_hash(&there), conversation_hash(&here));

    let broken = |worker: &Worker, hash: &str| {
        worker.call("check_links", json!({"text": link(hash, None)}))["unresolved"]
            .as_array()
            .unwrap()
            .len()
    };
    for worker in [&a, &b] {
        assert_eq!(broken(worker, &conversation_hash(&there)), 0);
        assert_eq!(broken(worker, &conversation_hash("another")), 1);
    }
    // As A wrote it before.
    assert_eq!(broken(&a, &key_hash(&here)), 0);
}

/// A link made before another worker's agent had a session names that agent
/// here once it has one.
#[test]
fn a_link_from_before_the_session_names_its_agent_on_every_worker() {
    timers(&[("COORDINATOR_POLL", "200"), ("AGENT_SCAN", "250")]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    let starting = b.0.agents_dir().join("starting");
    std::fs::create_dir_all(b.0.agents_dir()).unwrap();
    std::fs::write(&starting, "").unwrap();
    let pid = b.0.start_unnamed_agent(&b.0.dir, "late");
    let key = |worker: &Worker, session: &str| {
        worker.call("list_agents", json!({}))["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["session_id"] == session)
            .map(|agent| agent["conversation_key"].as_str().unwrap().to_owned())
    };
    let early = wait(|| "B lists its agent".into(), || key(&b, ""));
    std::fs::remove_file(&starting).unwrap();
    let _agent = b.0.agent_at(pid);
    let text = link(&conversation_hash(&early), None);
    for worker in [&a, &b] {
        wait(
            || {
                format!(
                    "the session is listed: {}",
                    worker.call("list_agents", json!({}))
                )
            },
            || key(worker, "late"),
        );
        let checked = worker.call("check_links", json!({ "text": text }));
        assert_eq!(checked["unresolved"], json!([]));
    }
}

/// A link this worker cannot place passes while another worker is not heard
/// from: one not linked, one that hangs, or all with the coordinator hanging or
/// away. None of them holds back what this worker knows itself past the 3 s
/// after which the harnesses' hooks hear nothing.
#[test]
fn a_link_passes_while_a_worker_that_may_hold_it_does_not_answer() {
    const BUDGET: Duration = Duration::from_millis(1000);
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("CHECK_LINKS", "1000"),
    ]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let _agent = a.0.start_agent(&a.0.dir, "own");
    let own = wait(
        || "A names its agent".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|agent| agent["session_id"] != "")
                .map(|agent| agent["conversation_key"].as_str().unwrap().to_owned())
        },
    );
    let elsewhere = link(&conversation_hash("elsewhere"), None);
    let malformed = "vendetta://conversation/short";
    let text = format!(
        "{elsewhere} {malformed} {}",
        link(&conversation_hash(&own), None)
    );
    let unresolved = || -> Vec<String> {
        a.call("check_links", json!({ "text": text }))["unresolved"]
            .as_array()
            .unwrap()
            .iter()
            .map(|link| link["link"].as_str().unwrap().to_owned())
            .collect()
    };
    let says = |what: &str, expected: &[&str]| {
        wait(
            || format!("{what}: {:?}", unresolved()),
            || (unresolved() == expected).then_some(()),
        );
    };
    says("with every worker answering", &[&elsewhere, malformed]);

    let other = StandIn::join(&coordinator, "other");
    let nothing: Answer = Arc::new(|method, _| match method {
        "list_agents" => Ok(json!({"agents": []})),
        "list_history" => Ok(json!({"entries": []})),
        _ => bail!("The stand-in serves no {method}"),
    });
    let empty = other.link(&coordinator, nothing);
    // As every worker does once linked, which names it to the others.
    empty
        .call("projects_sync", json!({"places": [{"place": "host"}]}))
        .unwrap();
    says("with another answering", &[&elsewhere, malformed]);
    empty.close();
    says("with it not linked", &[malformed]);

    // It hangs until released: the answer comes first, with A's own words.
    let (asked, released) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let hung = other.link(&coordinator, {
        let (asked, released) = (asked.clone(), released.clone());
        Arc::new(move |method, _| {
            asked.store(true, Ordering::Release);
            while !released.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            bail!("The stand-in serves no {method}")
        })
    });
    // Until one that waited its whole time: a listing kept from before, or a
    // link just gone, answers at once.
    let waits = |what: &str| {
        wait(
            || format!("{what} is waited for"),
            || {
                let started = Instant::now();
                assert_eq!(unresolved(), [malformed], "{what}");
                let took = started.elapsed();
                assert!(took < Duration::from_secs(3), "{what}: {took:?}");
                (took >= BUDGET).then_some(())
            },
        );
    };
    waits("the hung worker");
    assert!(asked.load(Ordering::Acquire));
    released.store(true, Ordering::Release);
    drop(hung);

    // Before it says anything more, which the worker would keep a while.
    coordinator.hold(true);
    waits("the hung coordinator");
    coordinator.hold(false);

    coordinator.cut();
    says("with the coordinator away", &[malformed]);
    coordinator.restore();
}

#[test]
fn another_workers_member_is_listed_with_its_manager_here() {
    timers(&[("COORDINATOR_POLL", "100"), ("AGENT_SCAN", "250")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    let a_id = a.join(&coordinator, "a");
    let lead = super::contained_limits::leads(&a);
    let b = StandIn::join(&coordinator, "b");
    let entry = |session: &str, managers: Value| {
        let inner = vendetta_protocol::conversation_key("boot", "claude", 7, "11", session);
        json!({"id": session, "pid": 7, "conversation_key": inner, "process_key": inner,
               "session_id": session, "title": session, "project": "p", "managers": managers,
               "provider": "claude", "state": "idle", "cwd": "/w"})
    };
    let led = vendetta_protocol::worker_key(&a_id, &lead).unwrap();
    // As b lists them: a manager on a by its worker key, its own by its own.
    let sub = entry("sub", json!([led]));
    let entries = json!({"agents": [entry("member", json!([led, sub["conversation_key"]])), sub,
                                    entry("alone", json!([]))]});
    let answer: Answer = Arc::new(move |method, _| match method {
        "list_agents" => Ok(entries.clone()),
        "list_history" => Ok(json!({"entries": []})),
        _ => bail!("no {method}"),
    });
    let link = b.link(&coordinator, answer);
    let theirs = |session: &str| super::contained::key(&b.id, session);
    for (manager, member) in [(&led, "member"), (&led, "sub"), (&theirs("sub"), "member")] {
        super::contained::put(&coordinator, &link, manager, &theirs(member));
    }
    let managers = |listing: &Value, session: &str| {
        let agents = listing["agents"].as_array().unwrap();
        let listed = agents.iter().find(|agent| agent["title"] == session);
        listed.map(|agent| agent["managers"].clone())
    };
    wait(
        || format!("a lists no manager: {}", a.call("list_agents", json!({}))),
        || {
            let listing = a.call("list_agents", json!({}));
            let mut both: Vec<String> =
                serde_json::from_value(managers(&listing, "member")?).ok()?;
            let mut named = vec![lead.clone(), theirs("sub")];
            both.sort();
            named.sort();
            (both == named
                && managers(&listing, "sub")? == json!([lead])
                && managers(&listing, "alone")? == json!([]))
            .then_some(())
        },
    );
}
