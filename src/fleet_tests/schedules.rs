//! Schedules on the coordinator (docs/dev/coordinator-state.md): this
//! process's worker `a` (enrolled first, so the Master's) with its scheduler
//! in-process, and a stand-in `b` that commits and claims as a worker does.
//! A run here fails `project_unknown` on its worker: no worker has the
//! project, so nothing starts.

use super::*;
use vendetta_base::link::wire::Own;

const PROJECT: &str = "git:example.org/nowhere";

/// This process's scheduler, as `vendetta schedule run` runs it.
pub(super) fn scheduler(worker: &Worker) {
    worker.0.run(|| {
        vendetta_instance::Builder::new()
            .name("test scheduler".into())
            .spawn(|| {
                let socket = vendetta_base::config::load_current()
                    .map(|config| config.tmux_socket())
                    .unwrap();
                vendetta_scheduler::command(
                    &vendetta_projects::scheduling::Worker,
                    Some(socket),
                    vendetta_scheduler::Command::Run { startup_id: None },
                )
                .expect("scheduler")
            })
            .unwrap();
    });
}

pub(super) fn listed(worker: &Worker, id: &str) -> Option<Value> {
    worker.call("list_schedules", json!({}))["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["schedule"]["id"] == id)
        .cloned()
}

fn runs(worker: &Worker, id: &str) -> Vec<Value> {
    worker.call("schedule_history", json!({"id": id}))["history"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// A schedule due in `seconds`, of the project no worker has.
pub(super) fn schedule(id: &str, seconds: i64, place: Option<&str>) -> (i64, Value) {
    let due = chrono::Utc::now().timestamp() + seconds;
    let at = chrono::DateTime::from_timestamp(due, 0)
        .unwrap()
        .to_rfc3339();
    let mut config = json!({"id": id, "at": at, "provider": "fixture", "prompt": format!("PROMPT {id}"),
                            "new": true, "project_id": PROJECT});
    if let Some(place) = place {
        config["place"] = json!(place);
    }
    (due, config)
}

/// `a`'s run of `id`, finished once, no sooner than `due`: it failed as
/// its worker's own place, no such project there.
fn fired(worker: &Worker, id: &str, due: i64) -> Vec<Value> {
    let events = wait(
        || format!("{id} did not run"),
        || {
            let events = runs(worker, id);
            events
                .last()
                .is_some_and(|event| event["finished_ms"].as_i64().is_some())
                .then_some(events)
        },
    );
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(events[0]["started_ms"].as_i64().unwrap() >= due * 1000);
    assert!(
        events[0]["error"]
            .as_str()
            .is_some_and(|error| error.contains("project_unknown")),
        "{events:?}"
    );
    events
}

/// The last schedule records the stand-in was told.
fn told(linked: &Linked, id: &str, check: impl Fn(&Value) -> bool) -> Value {
    linked.heard(|own| match own {
        Own::Schedules { records, .. } => records
            .iter()
            .map(|record| serde_json::to_value(record).unwrap())
            .find(|record| record["schedule"]["id"] == id && check(record)),
        _ => None,
    })
}

/// The runs of a worker that failed, or is not linked, are said to be missing,
/// and what another worker wrote obeys no terminal.
#[test]
fn past_runs_name_the_workers_that_did_not_answer() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "icons = \"text\"\n");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let fails = Arc::new(AtomicBool::new(false));
    let failing = fails.clone();
    let b_link = b.link(
        &coordinator,
        Arc::new(move |method, _| {
            anyhow::ensure!(method == "schedule_history", "b serves no {method}");
            anyhow::ensure!(!failing.load(Ordering::Acquire), "b's disk is full");
            Ok(
                json!({"history": [{"id": "review", "occurrence": "manual:1", "started_ms": 5,
                "provider": "fixture", "status": "failed", "error": "\u{1b}[2Jgone"}]}),
            )
        }),
    );
    // A place of the fleet, as every worker is once linked.
    b_link
        .call("projects_sync", json!({"places": [{"place": "host"}]}))
        .unwrap();
    let past = || a.owner("schedule_history", json!({}));
    let silent = |why: &str| {
        wait(
            || {
                format!(
                    "a does not say why b's runs are missing ({why}): {}",
                    past()
                )
            },
            || {
                let past = past();
                let silent = past["unanswered"].as_array()?;
                let said = silent.len() == 1
                    && silent[0]["id"] == b.id.as_str()
                    && silent[0]["name"] == "b"
                    && silent[0]["why"].as_str()?.contains(why);
                said.then_some(past)
            },
        )
    };
    let whole = wait(
        || format!("a does not list b's runs: {}", past()),
        || Some(past()).filter(|past| past["history"][0]["id"] == "review"),
    );
    assert_eq!(whole["history"][0]["error"], " [2Jgone", "{whole}");
    assert!(whole.get("unanswered").is_none(), "{whole}");

    fails.store(true, Ordering::Release);
    assert_eq!(silent("b's disk is full")["history"], json!([]));
    b_link.close();
    silent("Not linked");
}

/// What another worker ran of a schedule that prompts the Master is the owner's
/// alone: while the schedule is there, once it is removed, and when another of
/// its name is made. An agent reads the runs of the others, from the minute after
/// the one each was made in.
#[test]
fn an_agent_reads_no_run_another_worker_made_for_the_master() {
    timers(&[("COORDINATOR_POLL", "100"), ("COORDINATOR_TICK", "50")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let now = chrono::Utc::now().timestamp_millis();
    let ran = move |id: &str| {
        json!({"id": id, "occurrence": "manual:1", "started_ms": now - 600_000,
            "provider": "fixture", "status": "succeeded"})
    };
    let b_link = b.link(
        &coordinator,
        Arc::new(move |method, params| {
            anyhow::ensure!(method == "schedule_history", "b serves no {method}");
            let named = |id: &&str| params["id"].is_null() || params["id"] == **id;
            let runs: Vec<Value> = ["hub-tea", "review"]
                .into_iter()
                .filter(named)
                .map(ran)
                .collect();
            Ok(json!({ "history": runs }))
        }),
    );
    b_link
        .call("projects_sync", json!({"places": [{"place": "host"}]}))
        .unwrap();
    let record = |id: &str, master: bool, made_ms: i64| {
        let (plugin, session) = match master {
            true => (json!("hub"), json!("00000000-0000-4000-8000-000000000970")),
            false => (Value::Null, Value::Null),
        };
        json!({"schedule": {"id": id, "enabled": true, "provider": "fixture", "cwd": "/tmp",
                "tmux_session": "Work", "prompt": "Check it", "plugin": plugin, "master": master,
                "session_id": session},
            "created_minute": made_ms / 60_000, "last_claimed_minute": null, "last_outcome": null})
    };
    let commit = |id: &str, before: &Value, after: &Value| {
        b_link
            .call(
                "schedules_commit",
                json!({"changes": [{"id": id, "before": before, "after": after}]}),
            )
            .unwrap();
        wait(
            || format!("a does not have {id} as b left it: {after}"),
            || {
                let kept = a.0.run(vendetta_scheduler::records).unwrap();
                let kept = kept.iter().find(|record| record.schedule.id == id);
                let as_left = match kept {
                    Some(kept) => {
                        after["schedule"]["master"] == kept.schedule.master
                            && after["created_minute"] == kept.created_minute
                    }
                    None => after.is_null(),
                };
                as_left.then_some(())
            },
        );
    };
    let agent = a.0.start_agent(&a.0.dir, "reader");
    let read = |params: Value| a.0.as_agent(&agent, "schedule_history", params);
    let ids = |answer: Value| -> Vec<String> {
        let runs = answer["history"].as_array().unwrap().iter();
        runs.map(|run| run["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let the_owner_reads_both = || {
        let all = ids(a.owner("schedule_history", json!({})));
        assert_eq!(all, ["hub-tea", "review"]);
    };

    let none = Value::Null;
    let (tea, review) = (
        record("hub-tea", true, 0),
        record("review", false, now - 660_000),
    );
    commit("review", &none, &review);
    commit("hub-tea", &none, &tea);
    the_owner_reads_both();
    assert_eq!(ids(read(json!({})).unwrap()), ["review"]);
    assert_eq!(ids(read(json!({"id": "review"})).unwrap()), ["review"]);
    let refused = read(json!({"id": "hub-tea"})).unwrap_err().to_string();
    assert!(refused.contains("Schedule ID not found"), "{refused}");

    let unread = || {
        the_owner_reads_both();
        assert_eq!(ids(read(json!({})).unwrap()), ["review"]);
        assert!(ids(read(json!({"id": "hub-tea"})).unwrap()).is_empty());
    };
    commit("hub-tea", &tea, &none);
    unread();
    for made_ms in [now, now - 600_000] {
        let again = record("hub-tea", false, made_ms);
        commit("hub-tea", &none, &again);
        unread();
        commit("hub-tea", &again, &none);
    }
}

/// The worker dates a schedule recorded through its `schedule_sync`, and an
/// edit keeps that date.
#[test]
fn a_schedule_recorded_through_the_worker_is_dated_by_it() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    wait(
        || "a did not link".into(),
        || (a.status()["state"] == "linked").then_some(()),
    );
    let agent = a.0.start_agent(&a.0.dir, "maker");
    let sync = |before: &Value, after: &Value| {
        let change = json!({"id": "review", "before": before, "after": after});
        let params = json!({"method": "schedules_commit", "params": {"changes": [change]}});
        let answer = a.0.as_agent(&agent, "schedule_sync", params).unwrap();
        answer["records"][0].clone()
    };
    let minute = || chrono::Utc::now().timestamp().div_euclid(60);
    let record = json!({
        "schedule": {"id": "review", "enabled": true, "provider": "fixture", "cwd": "/tmp",
            "tmux_session": "Work", "prompt": "Check it", "session_id": null},
        "created_minute": 0, "last_claimed_minute": null, "last_outcome": null});

    let from = minute();
    let made = sync(&Value::Null, &record);
    let dated = made["created_minute"].as_i64().unwrap();
    assert!((from..=minute()).contains(&dated), "{made}");
    // Changed, it is as old as it was.
    let mut edited = made.clone();
    edited["schedule"]["prompt"] = json!("Check it twice");
    edited["created_minute"] = json!(0);
    let kept = sync(&made, &edited);
    assert_eq!(kept["schedule"]["prompt"], "Check it twice");
    assert_eq!(kept["created_minute"], dated, "{kept}");
    // What is no change is refused in words.
    for params in [json!("x"), json!({"changes": "x"}), json!({"changes": [1]})] {
        let odd = json!({"method": "schedules_commit", "params": params});
        let refused = a.0.as_agent(&agent, "schedule_sync", odd).unwrap_err();
        assert!(
            format!("{refused:#}").contains("schedules_commit"),
            "{refused:#}"
        );
    }
}

#[test]
fn schedules_fire_once_on_their_target_and_a_claim_waits_out_the_coordinator() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "icons = \"text\"\n");
    let a_id = a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    // Once the schedule made below is there.
    let ran_ms = chrono::Utc::now().timestamp_millis() + 60_000;
    let b_link = b.link_listing(
        &coordinator,
        Arc::new(move |method, params| {
            if method == "list_projects" {
                return Ok(json!({"projects": [], "runs": []}));
            }
            anyhow::ensure!(method == "schedule_history", "b serves no {method}");
            anyhow::ensure!(params["id"] == "on-b", "b ran no {params}");
            Ok(
                json!({"history": [{"id": "on-b", "occurrence": "manual:1", "started_ms": ran_ms,
                "provider": "fixture", "status": "completed"}]}),
            )
        }),
    );
    wait(
        || "a did not link".into(),
        || (a.status()["state"] == "linked").then_some(()),
    );
    scheduler(&a);

    // A schedule placed on b, made on a: b is its target, at its own place.
    let (_, config) = schedule("on-b", 600, Some("b"));
    let created = a.call("create_schedule", config);
    assert_eq!(created["place"], "b", "{created}");
    let record = wait(
        || format!("on-b is not targeted at b: {:?}", listed(&a, "on-b")),
        || listed(&a, "on-b").filter(|record| record["target"]["worker"] == b.id.as_str()),
    );
    assert!(record["target"]["epoch"].as_u64().unwrap() >= 1, "{record}");
    assert_eq!(record["target"]["place"], "host", "{record}");
    told(&b_link, "on-b", |record| {
        record["target"]["worker"] == b.id.as_str()
    });

    // Its past runs are b's, and a shows them.
    let past = runs(&a, "on-b");
    assert_eq!(past.len(), 1, "{past:?}");
    assert_eq!(past[0]["occurrence"], "manual:1");

    // A project's with no place, made on b: the Master's worker, a, fires it.
    let (due, config) = schedule("no-place", 2, None);
    let mut made = record.clone();
    for key in [
        "target",
        "last_claimed_at",
        "last_claimed_minute",
        "last_outcome",
    ] {
        made.as_object_mut().unwrap().remove(key);
    }
    let mut no_place = listed(&a, "on-b").unwrap()["schedule"].clone();
    no_place["id"] = json!("no-place");
    no_place.as_object_mut().unwrap().remove("place");
    no_place["at"] = config["at"].clone();
    made["schedule"] = no_place;
    let committed = b_link
        .call(
            "schedules_commit",
            json!({"changes": [{"id": "no-place", "before": null, "after": made}]}),
        )
        .unwrap();
    assert!(committed["version"].as_u64().is_some(), "{committed}");
    let record = wait(
        || {
            format!(
                "no-place is not targeted at a: {:?}",
                listed(&a, "no-place")
            )
        },
        || listed(&a, "no-place").filter(|record| record["target"]["worker"] == a_id.as_str()),
    );
    assert!(record["target"].get("place").is_none(), "{record}");
    fired(&a, "no-place", due);
    // Its claim reaches the coordinator, which tells b.
    told(&b_link, "no-place", |record| {
        record["last_claimed_at"].is_string() && record["last_outcome"]["finished"] == true
    });

    // A schedule b made with no project, by folder, stays b's: a never fires it.
    let mut by_folder = made.clone();
    by_folder["schedule"]["id"] = json!("by-folder");
    by_folder["schedule"]
        .as_object_mut()
        .unwrap()
        .remove("project_id");
    by_folder["schedule"]["cwd"] = json!("/tmp");
    by_folder["schedule"]["tmux_session"] = json!("Work");
    by_folder["schedule"]["at"] = schedule("", 1, None).1["at"].clone();
    let own = vendetta_protocol::conversation_key("", "fixture", 0, "", "on-b");
    by_folder["conversation"] = json!({"provider": "fixture", "session_id": "on-b",
        "conversation_key": own, "since_ms": 1});
    b_link
        .call(
            "schedules_commit",
            json!({"changes": [{"id": "by-folder", "before": null, "after": by_folder}]}),
        )
        .unwrap();
    wait(
        || {
            format!(
                "by-folder is not targeted at b: {:?}",
                listed(&a, "by-folder")
            )
        },
        || listed(&a, "by-folder").filter(|record| record["target"]["worker"] == b.id.as_str()),
    );
    // Its conversation is listed as b's, by the key b's chats have.
    let theirs = vendetta_protocol::worker_key(&b.id, &own).unwrap();
    for method in ["list_schedules", "scheduler_status"] {
        let listed = a.call(method, json!({}));
        let schedules = listed["schedules"].as_array().unwrap();
        let of = |record: &&Value| record["schedule"]["id"] == "by-folder";
        let record = schedules.iter().find(of).unwrap();
        assert_eq!(
            record["conversation"]["conversation_key"], theirs,
            "{method}"
        );
    }

    // A claim from a worker that is not the target is refused lease_stale;
    // the target's own is recorded.
    let record = listed(&a, "on-b").unwrap();
    let epoch = record["target"]["epoch"].as_u64().unwrap();
    let x = StandIn::join(&coordinator, "x");
    let x_link = x.link(&coordinator, refuse_all());
    for (link, target) in [
        (&x_link, record["target"].clone()),
        (&x_link, json!({"worker": x.id, "epoch": epoch})),
        (&b_link, json!({"worker": b.id, "epoch": epoch + 1})),
    ] {
        let mut claim = record.clone();
        claim["target"] = target;
        claim["last_claimed_minute"] = json!(1);
        let error = link
            .call("schedules_claim", json!({"record": claim}))
            .unwrap_err();
        assert!(format!("{error:#}").contains("lease_stale"), "{error:#}");
    }
    assert_eq!(
        listed(&a, "on-b").unwrap()["last_claimed_minute"],
        record["last_claimed_minute"]
    );
    drop(x_link);
    // a never ran what was b's: b's own run is all there is.
    assert_eq!(runs(&a, "by-folder"), Vec::<Value>::new());
    assert_eq!(runs(&a, "on-b"), past);

    // The coordinator unreachable before the next is due: a fires it from
    // its cache and tells the claim once it relinks. Changes wait for it.
    let (due, config) = schedule("bounce", 3, Some("a"));
    a.call("create_schedule", config);
    wait(
        || "bounce is not targeted at a".into(),
        || listed(&a, "bounce").filter(|record| record["target"]["worker"] == a_id.as_str()),
    );
    coordinator.cut();
    wait(
        || "a did not see the coordinator go".into(),
        || (a.status()["state"] != "linked").then_some(()),
    );
    let refused = a
        .try_call("create_schedule", schedule("later", 600, Some("b")).1)
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("coordinator_unreachable"),
        "{refused:#}"
    );
    let refused = a
        .try_call("disable_schedule", json!({"id": "bounce"}))
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("coordinator_unreachable"),
        "{refused:#}"
    );
    fired(&a, "bounce", due);
    let state = a.state().join("schedules/state.json");
    let unsynced = |state: &std::path::Path| -> Vec<Value> {
        serde_json::from_slice::<Value>(&std::fs::read(state).unwrap()).unwrap()["unsynced"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    assert!(
        unsynced(&state).contains(&json!("bounce")),
        "The offline claim was not kept"
    );
    coordinator.restore();
    told(&b_link, "bounce", |record| {
        record["last_claimed_at"].is_string()
    });
    wait(
        || "a still holds the claim it told".into(),
        || unsynced(&state).is_empty().then_some(()),
    );
    assert_eq!(runs(&a, "bounce").len(), 1);
}

/// A one-time schedule `id`, due in three seconds, for `agent`'s conversation.
fn once_for(worker: &Worker, id: &str, agent: &crate::world::Agent) {
    let at = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() + 3, 0).unwrap();
    worker.call(
        "create_schedule",
        json!({"id": id, "at": at.to_rfc3339(), "provider": "fixture",
            "session_id": agent.session, "cwd": worker.0.dir, "tmux_session": "Work",
            "prompt": format!("PROMPT {id}")}),
    );
}

/// The one run of `id`, once it is over.
fn the_run(worker: &Worker, id: &str) -> Value {
    let over = |run: &Value| run["finished_ms"].is_i64();
    let run = wait(
        || format!("{id} is not over: {:?}", runs(worker, id)),
        || runs(worker, id).pop().filter(over),
    );
    assert_eq!(runs(worker, id).len(), 1);
    run
}

/// Another chat's agent runs a tool that looks like an agent, as Claude's search and
/// `claude -p` do: a due schedule of an idle chat goes all the same.
#[test]
fn another_chats_busy_agent_stops_no_schedule() {
    timers(&[("SCHEDULE_WORKER_WAIT", "2000")]);
    let a = Worker::with_tmux("a", None, |_| String::new());
    let dir = &a.0.dir;
    a.0.launcher(false);
    std::fs::write(a.0.agents_dir().join("tool-busy"), "").unwrap();
    let start = |session: &str| {
        a.0.start_agent_in_tmux(a.tmux_socket(), "Work", dir, session)
    };
    let (busy, idle) = (start("busy"), start("idle"));
    // Its tool is what a look at the processes takes for an agent.
    wait(
        || "the busy agent runs no tool".into(),
        || {
            vendetta_agents::agents::discovery::processes()
                .values()
                .any(|(parent, name)| *parent == busy.pid && name == "fixture")
                .then_some(())
        },
    );
    scheduler(&a);
    once_for(&a, "remind", &idle);
    let run = the_run(&a, "remind");
    assert_eq!(run["status"], "succeeded", "{run}");
    wait(
        || "the idle chat did not get its prompt".into(),
        || (idle.received() == ["PROMPT remind"]).then_some(()),
    );
    assert!(busy.received().is_empty());
}

/// With a second agent in the chat's own pane, nothing is sent to either.
#[test]
fn a_second_agent_in_its_own_pane_refuses_a_schedule() {
    timers(&[("SCHEDULE_WORKER_WAIT", "1000")]);
    let a = Worker::with_tmux("a", None, |_| String::new());
    let [one, two] =
        a.0.start_two_in_a_pane(a.tmux_socket(), &a.0.dir, ["one", "two"]);
    scheduler(&a);
    once_for(&a, "remind", &one);
    let run = the_run(&a, "remind");
    assert_eq!(run["status"], "failed", "{run}");
    let error = run["error"].as_str().unwrap();
    assert!(error.contains("Another agent runs in the pane"), "{error}");
    assert!(one.received().is_empty() && two.received().is_empty());
}

/// A one-time run refused for what passes keeps its turn, and goes once it has passed.
#[test]
fn a_refusal_that_passes_does_not_end_a_one_time_schedule() {
    timers(&[("SCHEDULE_WORKER_WAIT", "60000")]);
    let a = Worker::with_tmux("a", None, |_| String::new());
    let [one, two] =
        a.0.start_two_in_a_pane(a.tmux_socket(), &a.0.dir, ["one", "two"]);
    scheduler(&a);
    once_for(&a, "remind", &one);
    // Its history is read only once a run is over.
    wait(
        || "the run did not begin".into(),
        || {
            a.0.run(|| vendetta_scheduler::is_under_way("remind"))
                .then_some(())
        },
    );
    // SAFETY: a signal to the test's own process.
    unsafe { libc::kill(two.pid as i32, libc::SIGKILL) };
    let run = the_run(&a, "remind");
    assert_eq!(run["status"], "succeeded", "{run}");
    wait(
        || "the chat did not get its prompt".into(),
        || (one.received() == ["PROMPT remind"]).then_some(()),
    );
}
