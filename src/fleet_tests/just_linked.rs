//! What is done right after a computer linked, whose lists the coordinator has
//! not heard yet: an action waits for the one it decides by, and what only
//! shows a list never does.

use super::{app_delete::connect, served::bridged, *};
use anyhow::ensure;
use std::collections::BTreeSet;
use vendetta_coordinator::coordinator::joins::alert_id;

const FOLDER: &str = "/shop";
const ALERT: u64 = 4_000;

/// A computer's lists, those of `held` not read until they are let go (it reads
/// them one after the other, as in `LISTS`), and what it was asked besides.
#[derive(Default)]
struct Lab {
    held: Mutex<BTreeSet<&'static str>>,
    let_go: Condvar,
    asked: Mutex<Vec<(String, Value)>>,
}

impl Lab {
    fn holding(held: &[&'static str]) -> Arc<Self> {
        let lab = Self::default();
        lab.held.lock().unwrap().extend(held);
        Arc::new(lab)
    }

    fn tell(&self, method: &str) {
        self.held.lock().unwrap().remove(method);
        self.let_go.notify_all();
    }

    fn asked(&self, method: &str) -> Option<Value> {
        let asked = self.asked.lock().unwrap();
        let one = asked.iter().find(|(asked, _)| asked == method);
        one.map(|(_, params)| params.clone())
    }

    fn answer(self: &Arc<Self>) -> Answer {
        let lab = self.clone();
        Arc::new(move |method, params| {
            let held = lab.held.lock().unwrap();
            let held = (lab.let_go).wait_timeout_while(held, WAIT, |held| held.contains(method));
            ensure!(!held.unwrap().1.timed_out(), "{method} was not let go");
            Ok(match method {
                "hello" => json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "",
                    "build": {"version": "0"}}),
                "list_agents" => json!({"agents": []}),
                "list_history" => json!({"entries": []}),
                "overview" => json!({"attention": [], "running": [], "ready": [], "ended": []}),
                "list_projects" => json!({"projects": []}),
                "project_files" => json!({"files": [{"folder": FOLDER, "project": "shop",
                    "state": "trusted", "trusted": true, "hash": "h", "schedules": [], "pending": [], "agents": [], "workflows": []}]}),
                "alerts" => json!({"alerts": [{"id": ALERT, "text": "Tea"}]}),
                "live" => json!({"activities": []}),
                "agent_notes" => json!({"notes": []}),
                "notifications" => json!({"notifications": [{"id": ALERT, "text": "Tea"}]}),
                "pictures" => json!({"pictures": [{"conversation_key": "k", "picture": "drawn"}]}),
                _ => {
                    let asked = (method.to_owned(), params);
                    lab.asked.lock().unwrap().push(asked);
                    json!({"id": "its own"})
                }
            })
        })
    }
}

fn quick(wait: &str) {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("AGENT_SCAN", "250"),
        ("ADOPT_DEVICES", "0"),
        ("LIST_WAIT", wait),
    ]);
}

/// A worker, and a computer that has just linked, holding back `held`.
fn just_linked(held: &[&'static str]) -> (Coordinator, Worker, Arc<Lab>, StandIn, Linked) {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let stand_in = StandIn::join(&coordinator, "lab");
    // A knows the computer before it links.
    wait(
        || "A knows lab".into(),
        || {
            let known = a.0.run(crate::worker::coordinator::workers).workers;
            known.iter().any(|one| one.name == "lab").then_some(())
        },
    );
    let lab = Lab::holding(held);
    let linked = stand_in.link_just_now(&coordinator, lab.answer());
    (coordinator, a, lab, stand_in, linked)
}

/// Long enough for what does not wait to have answered.
const MOMENT: Duration = Duration::from_millis(150);

#[test]
fn an_action_waits_for_the_list_it_decides_by_and_goes_on_once_it_comes() {
    // Longer than the test may take: only the list lets the action go on.
    quick("15000");
    let (_coordinator, a, lab, stand_in, _linked) = just_linked(&["project_files", "alerts"]);
    let id = alert_id(&stand_in.id, ALERT);
    a.0.owner();
    thread::scope(|scope| {
        let start = vendetta_instance::scoped(scope, || {
            a.try_owner("start_declared", json!({"folder": FOLDER, "id": "writer"}))
        });
        // sleep-ok: nothing shows that the start waits for the list.
        thread::sleep(MOMENT);
        assert!(!start.is_finished(), "{:?}", start.join().unwrap());
        // What only shows a list answers meanwhile.
        let began = Instant::now();
        a.call("project_files", json!({}));
        a.call("alerts", json!({}));
        a.call("list_agents", json!({}));
        assert!(began.elapsed() < WAIT / 4, "{:?}", began.elapsed());
        assert!(!start.is_finished());
        lab.tell("project_files");
        start.join().unwrap().unwrap();
    });
    assert_eq!(lab.asked("start_declared").unwrap()["id"], "writer");
    thread::scope(|scope| {
        let cancel =
            vendetta_instance::scoped(scope, || a.try_owner("cancel_alert", json!({"id": id})));
        // sleep-ok: nothing shows that the cancel waits for the list.
        thread::sleep(MOMENT);
        assert!(!cancel.is_finished(), "{:?}", cancel.join().unwrap());
        lab.tell("alerts");
        assert_eq!(cancel.join().unwrap().unwrap()["id"], id);
    });
    assert_eq!(lab.asked("cancel_alert").unwrap()["id"], ALERT);
}

#[test]
fn an_action_whose_list_never_comes_is_refused_with_why() {
    quick("100");
    let (_coordinator, a, lab, stand_in, _linked) =
        just_linked(&["project_files", "alerts", "list_projects"]);
    let refused = |method: &str, params: Value| {
        let began = Instant::now();
        let error = a.try_owner(method, params).unwrap_err();
        assert!(began.elapsed() < WAIT / 2, "{:?}", began.elapsed());
        format!("{error:#}")
    };
    let said = refused("cancel_alert", json!({"id": alert_id(&stand_in.id, ALERT)}));
    assert!(said.starts_with("worker_unreachable: lab"), "{said}");
    assert!(said.contains("not told this list"), "{said}");
    let said = refused("start_declared", json!({"folder": FOLDER, "id": "writer"}));
    assert!(said.starts_with("worker_unreachable: lab"), "{said}");
    let said = refused(
        "create_agent",
        json!({"provider": "claude", "project_id": "its-own"}),
    );
    assert!(said.starts_with("worker_unreachable: lab"), "{said}");
    assert!(lab.asked.lock().unwrap().is_empty());
    // Told, one that is not there is said to be so.
    for list in ["list_projects", "project_files", "alerts"] {
        lab.tell(list);
    }
    wait(
        || "lab's alerts are not told".into(),
        || {
            let said = refused("cancel_alert", json!({"id": alert_id(&stand_in.id, 1)}));
            said.starts_with("No alert").then_some(())
        },
    );
}

/// Each list a worker reads of the others', the agents too, waits only for one
/// that is on its way, and only as long as the action says.
#[test]
fn only_a_read_that_says_how_long_waits_for_a_list() {
    quick("15000");
    let coordinator = Coordinator::start("");
    let (asks, late) = (
        StandIn::join(&coordinator, "asks"),
        StandIn::join(&coordinator, "late"),
    );
    let asks = asks.link_listing(&coordinator, Lab::holding(&[]).answer());
    // The agents first, then as it reads them.
    let lists = [
        "list_agents",
        "list_history",
        "overview",
        "list_projects",
        "project_files",
        "alerts",
        "agent_notes",
        "live",
    ];
    let lab = Lab::holding(&lists);
    let linked = late.link_just_now(&coordinator, lab.answer());
    let read = |method: &str, wait_ms: u64| {
        let asked = json!({"method": method, "params": {}, "wait_ms": wait_ms});
        asks.call("fleet_list", asked).unwrap()["workers"][0].clone()
    };
    for method in lists {
        let began = Instant::now();
        assert!(read(method, 0)["error"].is_string(), "{method}");
        assert!(
            began.elapsed() < WAIT / 4,
            "{method}: {:?}",
            began.elapsed()
        );
        let began = Instant::now();
        assert!(read(method, 50)["error"].is_string(), "{method}");
        let took = began.elapsed();
        assert!(took >= Duration::from_millis(50), "{method}: {took:?}");
        thread::scope(|scope| {
            let waits = scope.spawn(|| read(method, 15_000));
            // sleep-ok: nothing shows that the read waits for the list.
            thread::sleep(Duration::from_millis(50));
            assert!(!waits.is_finished(), "{method}");
            lab.tell(method);
            if method == "list_agents" {
                linked.tells();
            }
            let told = waits.join().unwrap();
            assert!(told["result"].is_object(), "{method}: {told}");
        });
    }
    // One that goes meanwhile is waited for no longer.
    linked.close();
    let lab = Lab::holding(&["alerts"]);
    let linked = late.link_just_now(&coordinator, lab.answer());
    thread::scope(|scope| {
        let waits = scope.spawn(|| {
            let asked = json!({"method": "alerts", "params": {}, "wait_ms": 15_000});
            let began = Instant::now();
            asks.call("fleet_list", asked).unwrap();
            began.elapsed()
        });
        // sleep-ok: nothing shows that the read waits for the list.
        thread::sleep(Duration::from_millis(50));
        assert!(!waits.is_finished());
        linked.close();
        let took = waits.join().unwrap();
        assert!(took < Duration::from_secs(10), "{took:?}");
    });
}

#[test]
fn the_apps_cancel_waits_for_a_list_beside_its_other_calls() {
    quick("15000");
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let stand_in = StandIn::join(&coordinator, "lab");
    let lab = Lab::holding(&["alerts", "pictures"]);
    let _linked = stand_in.link_just_now(&coordinator, lab.answer());
    let app = connect(&socket);
    let marked = alert_id(&stand_in.id, ALERT);
    for id in [marked, ALERT] {
        lab.asked.lock().unwrap().clear();
        thread::scope(|scope| {
            let waits = scope.spawn(|| app.call("cancel_alert", json!({"id": id})));
            // On the same connection, after it.
            // sleep-ok: nothing shows that the call is there, before those after it.
            thread::sleep(Duration::from_millis(50));
            let began = Instant::now();
            app.call("list_agents", json!({})).unwrap();
            app.call("alerts", json!({})).unwrap();
            // A picture is never waited for: it is asked for again.
            if id == marked {
                let picture = app.call("picture_read", json!({"id": "drawn"}));
                let said = format!("{:#}", picture.unwrap_err());
                assert!(said.contains("not told this list yet"), "{said}");
            }
            assert!(began.elapsed() < WAIT / 4, "{:?}", began.elapsed());
            lab.tell("alerts");
            assert_eq!(waits.join().unwrap().unwrap()["id"], id);
        });
        assert_eq!(lab.asked("cancel_alert").unwrap()["id"], ALERT);
    }
    lab.tell("pictures");
    wait(
        || "the picture is not read".into(),
        || app.call("picture_read", json!({"id": "drawn"})).ok(),
    );
    assert_eq!(lab.asked("picture_read").unwrap()["id"], "drawn");
}

/// What starts by a project or its file, and an alert's plain number, go by the
/// owner's computers alone: a made host's list is not waited for there.
#[test]
fn a_made_hosts_list_is_waited_for_only_where_it_may_decide() {
    quick("15000");
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let lab = StandIn::join(&coordinator, "lab");
    let asks = lab.link_listing(&coordinator, Lab::holding(&[]).answer());
    let host = super::contained::made(&coordinator, &lab, &asks, "made");
    let held = Lab::holding(&["list_projects", "project_files", "alerts"]);
    let _host = host.link_just_now(&coordinator, held.answer());
    let read = |method: &str, wait_ms: u64| {
        let began = Instant::now();
        let asked = json!({"method": method, "params": {}, "wait_ms": wait_ms});
        let listed = asks.call("fleet_list", asked).unwrap();
        assert!(listed["workers"][0]["error"].is_string(), "{listed}");
        began.elapsed()
    };
    for method in ["list_projects", "project_files"] {
        let took = read(method, 15_000);
        assert!(took < WAIT / 4, "{method}: {took:?}");
    }
    assert!(read("alerts", 50) >= Duration::from_millis(50));
    let app = connect(&socket);
    let began = Instant::now();
    let _ = app.call("cancel_alert", json!({"id": 7}));
    assert!(began.elapsed() < WAIT / 4, "{:?}", began.elapsed());
}

#[test]
fn an_app_hears_why_an_alert_can_not_be_found_yet() {
    quick("100");
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "app");
    let stand_in = StandIn::join(&coordinator, "lab");
    let lab = Lab::holding(&["alerts", "pictures"]);
    let _linked = stand_in.link_just_now(&coordinator, lab.answer());
    let app = connect(&socket);
    for (method, params) in [
        ("cancel_alert", json!({"id": alert_id(&stand_in.id, ALERT)})),
        ("cancel_alert", json!({"id": ALERT})),
        ("picture_read", json!({"id": "drawn"})),
    ] {
        let said = format!("{:#}", app.call(method, params).unwrap_err());
        assert_eq!(
            said,
            "worker_unreachable: lab: It has not told this list yet"
        );
    }
    assert!(lab.asked.lock().unwrap().is_empty());
}

#[test]
fn a_delivery_is_reported_once_the_computers_list_came() {
    quick("15000");
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, socket) = bridged(scratch.path(), "ntfy");
    let stand_in = StandIn::join(&coordinator, "lab");
    let lab = Lab::holding(&["notifications"]);
    let _linked = stand_in.link_just_now(&coordinator, lab.answer());
    let ntfy = wait(
        || "the coordinator serves its ntfy".into(),
        || vendetta_protocol_rt::Client::connect(&socket, "ntfy").ok(),
    );
    ntfy.call("deliver_notifications", json!({})).unwrap();
    let report = json!({"id": alert_id(&stand_in.id, ALERT), "delivered": true});
    let began = Instant::now();
    ntfy.call("notification_delivered", report).unwrap();
    ntfy.call("notifications", json!({})).unwrap();
    assert!(began.elapsed() < WAIT / 4, "{:?}", began.elapsed());
    assert!(lab.asked("notification_delivered").is_none());
    lab.tell("notifications");
    let told = wait(
        || "lab hears that its alert was delivered".into(),
        || lab.asked("notification_delivered"),
    );
    assert_eq!(told, json!({"id": ALERT, "delivered": true}));
}
