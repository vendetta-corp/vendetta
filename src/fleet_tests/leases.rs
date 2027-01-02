//! Grants end to end (docs/dev/coordinator.md): two workers, each with a scripted plugin that
//! runs once. The plugin records a failure when it starts while another copy of it lives.

use super::*;
use std::{collections::BTreeSet, path::Path};

const TTL_MS: u64 = 3000;
/// For a test that says how soon a plugin stops: it has TTL/6 after the grant's own end here
/// to be seen to, 1.5 s, on a loaded computer too.
const ROOMY_MS: u64 = 9000;

fn ttl() -> Duration {
    Duration::from_millis(TTL_MS)
}

/// Ends when its input does, or only when killed.
const POLITE: &str = "exec cat >/dev/null";
const STUBBORN: &str = "trap '' TERM; while :; do sleep 0.05; done";

/// Plugin `pager` for the worker `name`, its processes known in `shared`.
fn pager(shared: &Path, name: &str, then: &str) -> String {
    let dir = shared.display();
    let script = format!(
        "if ! (set -C; echo $$ > {dir}/lock) 2>/dev/null; then old=$(cat {dir}/lock); \
         if kill -0 $old 2>/dev/null; then echo \"$old $$\" >> {dir}/twice; fi; \
         echo $$ > {dir}/lock; fi; echo $$ >> {dir}/{name}.pids; {then}"
    );
    format!(
        "[plugins.pager]\ncommand = [\"/bin/sh\", \"-c\", {}]\nruns = \"once\"\n",
        toml::Value::String(script)
    )
}

/// Adds `toml` to the config of a joined worker and applies it.
fn add(worker: &Worker, toml: &str) {
    let path = worker.0.config();
    let before = std::fs::read_to_string(path).unwrap();
    std::fs::write(path, format!("{before}\n{toml}")).unwrap();
    worker.call("config_reload", json!({}));
}

fn pids(shared: &Path, name: &str) -> Vec<i32> {
    std::fs::read_to_string(shared.join(format!("{name}.pids")))
        .unwrap_or_default()
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect()
}

fn pid(shared: &Path, name: &str) -> Option<i32> {
    running(&shared.join(format!("{name}.pids")))
}

fn starts(shared: &Path, name: &str) -> i32 {
    wait_for(
        4 * ttl(),
        || format!("{name} did not start it"),
        &mut || pid(shared, name),
    )
}

fn never_twice(shared: &Path) {
    let twice = std::fs::read_to_string(shared.join("twice")).unwrap_or_default();
    assert_eq!(twice, "", "two lived at once");
}

fn epoch(worker: &Worker) -> Option<u64> {
    worker.status()["leases"][0]["epoch"].as_u64()
}

struct Two {
    coordinator: Coordinator,
    /// `b`'s own way to the coordinator, cut without `a`'s.
    relay: Arc<Relay>,
    a: Worker,
    b: Worker,
    shared: tempfile::TempDir,
}

/// A coordinator and two joined workers, neither with the plugin yet.
fn two(ttl_ms: u64) -> Two {
    timers(&[
        ("LEASE_TTL", &ttl_ms.to_string()),
        ("COORDINATOR_POLL", "100"),
    ]);
    let coordinator = Coordinator::start("");
    let relay = Relay::start(
        (coordinator.direct.trim_start_matches("http://"))
            .parse()
            .unwrap(),
    );
    let a = Worker::start("a", "icons = \"text\"\n");
    let b = Worker::start("b", "icons = \"text\"\n");
    a.join(&coordinator, "a");
    let url = format!("http://{}", relay.address);
    b.0.enroll(&url, &coordinator.invite("b"), Some("b"), &[])
        .unwrap();
    b.0.linked_to(&coordinator.world, "b");
    Two {
        coordinator,
        relay,
        a,
        b,
        shared: vendetta_layers_testing::tempdir().unwrap(),
    }
}

#[test]
fn a_holder_that_dies_is_taken_over_from() {
    let two = two(TTL_MS);
    let shared = two.shared.path();
    add(&two.a, &pager(shared, "a", POLITE));
    let first = starts(shared, "a");
    add(&two.b, &pager(shared, "b", POLITE));
    two.a.0.kill().unwrap();
    starts(shared, "b");
    assert!(!alive(first));
    never_twice(shared);
}

#[test]
fn a_holder_cut_off_stops_before_another_starts_and_stays_out() {
    let two = two(TTL_MS);
    let shared = two.shared.path();
    add(&two.b, &pager(shared, "b", STUBBORN));
    let held = starts(shared, "b");
    add(&two.a, &pager(shared, "a", POLITE));
    two.relay.cut(true);
    let moved = starts(shared, "a");
    assert!(!alive(held), "the holder cut off still runs it");
    never_twice(shared);

    // Back, it stays out.
    two.relay.cut(false);
    two.b.0.linked_to(&two.coordinator.world, "b");
    // sleep-ok: nothing moves in twice the LEASE_TTL
    thread::sleep(2 * ttl());
    assert_eq!(pid(shared, "a"), Some(moved));
    assert_eq!(pids(shared, "b"), [held]);
    never_twice(shared);
}

#[test]
fn a_coordinator_back_within_the_grant_changes_nothing_and_later_starts_it_once() {
    const LONG_MS: u64 = 6000;
    let long = Duration::from_millis(LONG_MS);
    let mut two = two(LONG_MS);
    let shared = two.shared.path().to_owned();
    add(&two.a, &pager(&shared, "a", POLITE));
    let first = starts(&shared, "a");
    add(&two.b, &pager(&shared, "b", POLITE));
    let granted = wait(|| "a holds nothing".into(), || epoch(&two.a));

    two.coordinator.restart("", &[], || {});
    // sleep-ok: past the LEASE_TTL the restarted coordinator waits
    thread::sleep(long * 3 / 2);
    assert_eq!(pid(&shared, "a"), Some(first));
    assert_eq!(epoch(&two.a), Some(granted));
    assert_eq!(pids(&shared, "b"), [0; 0]);

    two.coordinator.cut();
    wait_for(2 * long, || "it ran on past its grant".into(), &mut || {
        (!alive(first)).then_some(())
    });
    two.coordinator.restart("", &[], || {});
    wait_for(4 * long, || "nobody started it again".into(), &mut || {
        pid(&shared, "a").or_else(|| pid(&shared, "b"))
    });
    // sleep-ok: nothing more starts in a LEASE_TTL
    thread::sleep(long);
    assert_eq!(pids(&shared, "a").len() + pids(&shared, "b").len(), 2);
    never_twice(&shared);
}

/// An "internet" of this computer's own for the workers to find, gone once dropped.
pub(super) struct Internet {
    address: std::net::SocketAddr,
    gone: Arc<AtomicBool>,
    serves: Option<thread::JoinHandle<()>>,
}

impl Internet {
    /// Named to every worker started after.
    pub(super) fn up() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let gone = Arc::new(AtomicBool::new(false));
        let stop = gone.clone();
        let serves = thread::spawn(move || {
            for _ in listener.incoming() {
                if stop.load(Ordering::Acquire) {
                    break;
                }
            }
        });
        // SAFETY: as `timers`: before a worker's thread reads it.
        unsafe { std::env::set_var("VENDETTA_TEST_INTERNET_ADDRESSES", address.to_string()) };
        timers(&[("INTERNET_CHECK", "200")]);
        Self {
            address,
            gone,
            serves: Some(serves),
        }
    }
}

impl Drop for Internet {
    fn drop(&mut self) {
        self.gone.store(true, Ordering::Release);
        let _ = std::net::TcpStream::connect(self.address);
        if let Some(serves) = self.serves.take() {
            let _ = serves.join();
        }
    }
}

fn fence(worker: &Worker) -> anyhow::Result<()> {
    worker.0.run(|| crate::worker::leases::fence("pager"))
}

#[test]
fn with_internet_it_runs_on_while_the_coordinator_is_away() {
    let internet = Internet::up();
    let two = two(TTL_MS);
    let shared = two.shared.path();
    add(&two.a, &pager(shared, "a", POLITE));
    let first = starts(shared, "a");
    let granted = wait(|| "a holds nothing".into(), || epoch(&two.a));

    two.coordinator.cut();
    // sleep-ok: three LEASE_TTLs without the coordinator
    thread::sleep(3 * ttl());
    assert_eq!(pid(shared, "a"), Some(first));
    fence(&two.a).unwrap();

    two.coordinator.restore();
    two.a.0.linked_to(&two.coordinator.world, "a");
    // sleep-ok: nothing changes in twice the LEASE_TTL
    thread::sleep(2 * ttl());
    assert_eq!(pid(shared, "a"), Some(first));
    assert_eq!(epoch(&two.a), Some(granted));
    assert_eq!(pids(shared, "a"), [first]);
    drop(internet);
}

/// Waits, as long as a grant under [`ROOMY_MS`] takes, until `a` has started it.
fn started_roomy(shared: &Path) -> i32 {
    wait(|| "a did not start it".into(), || pid(shared, "a"))
}

/// The process `first` ends before the coordinator would give its job to another.
fn stops_in_time(first: i32) {
    let within = Duration::from_millis(ROOMY_MS);
    wait_for(within, || "it ran on without internet".into(), &mut || {
        (!alive(first)).then_some(())
    });
}

#[test]
fn with_the_internet_gone_too_after_a_relink_it_stops_in_time() {
    let internet = Internet::up();
    let two = two(ROOMY_MS);
    let shared = two.shared.path();
    add(&two.a, &pager(shared, "a", POLITE));
    let first = started_roomy(shared);
    // Away once and back: the next time is not the first.
    two.coordinator.cut();
    wait(
        || "a is still linked".into(),
        || (two.a.status()["state"] != "linked").then_some(()),
    );
    two.coordinator.restore();
    two.a.0.linked_to(&two.coordinator.world, "a");

    two.coordinator.cut();
    // sleep-ok: two LEASE_TTLs on the internet alone
    thread::sleep(2 * Duration::from_millis(ROOMY_MS));
    assert_eq!(pid(shared, "a"), Some(first));
    fence(&two.a).unwrap();
    drop(internet);
    stops_in_time(first);
    assert!(fence(&two.a).is_err());
}

#[test]
fn without_internet_it_stops_before_the_ttl_is_over() {
    let internet = Internet::up();
    drop(internet);
    let two = two(ROOMY_MS);
    let shared = two.shared.path();
    add(&two.a, &pager(shared, "a", POLITE));
    let first = started_roomy(shared);

    two.coordinator.cut();
    stops_in_time(first);
}

#[test]
fn taken_over_meanwhile_it_stops_once_linked_again() {
    let _internet = Internet::up();
    let two = two(TTL_MS);
    let shared = two.shared.path();
    add(&two.b, &pager(shared, "b", POLITE));
    let held = starts(shared, "b");
    add(&two.a, &pager(shared, "a", POLITE));
    two.relay.cut(true);
    let moved = starts(shared, "a");
    assert!(alive(held), "with internet it runs on");

    two.relay.cut(false);
    two.b.0.linked_to(&two.coordinator.world, "b");
    wait_for(ttl(), || "both still run it".into(), &mut || {
        (!alive(held)).then_some(())
    });
    assert!(fence(&two.b).is_err());
    // sleep-ok: nothing moves back in twice the LEASE_TTL
    thread::sleep(2 * ttl());
    assert_eq!(pid(shared, "a"), Some(moved));
    assert_eq!(pids(shared, "b"), [held]);
}

#[test]
fn a_holder_the_owner_removed_stops_before_another_starts_though_it_has_internet() {
    let _internet = Internet::up();
    let two = two(TTL_MS);
    let shared = two.shared.path();
    add(&two.b, &pager(shared, "b", POLITE));
    let held = starts(shared, "b");
    add(&two.a, &pager(shared, "a", POLITE));
    let b = two.b.status()["worker_id"].as_str().unwrap().to_owned();

    two.coordinator.call("coordinator_remove", json!({"id": b}));
    starts(shared, "a");
    assert!(!alive(held), "the removed computer still runs it");
    never_twice(shared);
    // sleep-ok: it stays stopped in twice the LEASE_TTL
    thread::sleep(2 * ttl());
    assert_eq!(pids(shared, "b"), [held]);
}

#[test]
fn every_computer_reads_where_it_runs_by_name() {
    let two = two(TTL_MS);
    let shared = two.shared.path();
    add(&two.a, &pager(shared, "a", POLITE));
    starts(shared, "a");
    add(&two.b, &pager(shared, "b", POLITE));
    let run = json!({"plugin": "pager", "job": "pager", "runs_on": "a", "next": "b",
        "cannot": []});
    for worker in [&two.a, &two.b] {
        let said = std::cell::RefCell::new(Value::Null);
        wait(
            || format!("said {}", said.borrow()),
            || {
                *said.borrow_mut() = worker.owner("plugin_runs", json!({}));
                (*said.borrow() == json!({"away": false, "jobs": [run]})).then_some(())
            },
        );
    }

    // Away, the one that holds it says what it knows.
    two.coordinator.cut();
    wait(
        || "a does not say the coordinator is away".into(),
        || {
            let said = two.a.owner("plugin_runs", json!({}));
            (said["away"] == true).then_some(())
        },
    );
}

#[test]
fn two_that_start_together_run_it_once() {
    let two = two(TTL_MS);
    let shared = two.shared.path();
    thread::scope(|scope| {
        for (worker, name) in [(&two.a, "a"), (&two.b, "b")] {
            let toml = pager(shared, name, POLITE);
            scope.spawn(move || add(worker, &toml));
        }
    });
    wait(
        || "nobody started it".into(),
        || pid(shared, "a").or_else(|| pid(shared, "b")),
    );
    // sleep-ok: no second one starts in twice the LEASE_TTL
    thread::sleep(2 * ttl());
    assert_eq!(pids(shared, "a").len() + pids(shared, "b").len(), 1);
    never_twice(shared);
}

#[test]
fn with_no_rules_every_plugin_that_runs_once_is_granted() {
    timers(&[
        ("LEASE_TTL", &TTL_MS.to_string()),
        ("COORDINATOR_POLL", "100"),
    ]);
    let coordinator = Coordinator::start("");
    let worker = Worker::start("a", "icons = \"text\"\n");
    worker.join(&coordinator, "a");

    let mut plugins = toml::Table::new();
    let mut jobs = BTreeSet::new();
    for name in vendetta_plugins::shipped_with_settings() {
        let manifest = vendetta_plugins::shipped_manifest(name).unwrap();
        if manifest.runs != vendetta_plugins::Runs::Once {
            continue;
        }
        let mut table = toml::Table::new();
        table.insert("command".into(), vec!["/bin/cat"].into());
        // What it can't run without, set to something.
        let effective = toml::from_str(&format!("[plugins.{name}]")).unwrap();
        for (parts, node) in crate::worker::config_check::lacks(name, &effective) {
            let value: toml::Value = if node.is_table() {
                toml::Table::from_iter([("command".to_owned(), vec!["/bin/sh"].into())]).into()
            } else {
                "1".into()
            };
            table.insert(parts.last().unwrap().clone(), value);
        }
        // A git proxy with no hosts has nothing to serve.
        if name == "git-proxy" {
            let hosts = toml::toml! { "git.example.dev" = { token = ["true"] } };
            table.insert("hosts".into(), hosts.into());
        }
        let owner = table.get("owner_id").and_then(|owner| owner.as_str());
        jobs.insert(vendetta_protocol::rpc::coordinator::plugin_job(name, owner));
        plugins.insert(name.into(), table.into());
    }
    let config = toml::Table::from_iter([("plugins".to_owned(), plugins.into())]);
    add(&worker, &config.to_string());

    let granted = std::cell::RefCell::new(BTreeSet::new());
    wait(
        || format!("granted {:?} of {jobs:?}", granted.borrow()),
        || {
            let listed = coordinator.call("list_workers", json!({}));
            let leases = listed["workers"][0]["leases"].as_array().unwrap();
            *granted.borrow_mut() = leases
                .iter()
                .map(|lease| lease["job"].as_str().unwrap().to_owned())
                .collect();
            (*granted.borrow() == jobs).then_some(())
        },
    );
}

/// Replaces the coordinator's placement rules, which it rereads as it runs.
fn rules(coordinator: &Coordinator, placement: &str) {
    let path = coordinator
        .world
        .run(vendetta_base::settings::coordinator_file::config_path);
    let config = std::fs::read_to_string(&path).unwrap();
    let kept = config.split("[[placement]]").next().unwrap();
    std::fs::write(&path, format!("{kept}{placement}")).unwrap();
}

fn pager_on(workers: &str) -> String {
    format!("[[placement]]\nplugins = \"pager\"\non = {workers}\n")
}

/// `name` starts it, and `other`'s process is gone by then.
fn moves(shared: &Path, name: &str, other: i32) -> i32 {
    let new = starts(shared, name);
    assert!(!alive(other), "the one before still runs it");
    never_twice(shared);
    new
}

#[test]
fn it_goes_back_to_the_preferred_computer_only_once_that_one_is_steady() {
    const STEADY: Duration = Duration::from_secs(6);
    timers(&[("LEASE_STEADY", "6000")]);
    let two = two(TTL_MS);
    let shared = two.shared.path();
    rules(
        &two.coordinator,
        &pager_on(r#"[{ worker = "b" }, { worker = "a" }]"#),
    );
    add(&two.a, &pager(shared, "a", POLITE));
    let first = starts(shared, "a");
    add(&two.b, &pager(shared, "b", POLITE));

    // It flaps for twice the steady time: each loss of its link starts that anew.
    let flapping = Instant::now();
    while flapping.elapsed() < 2 * STEADY {
        // sleep-ok: linked for a third of the steady time
        thread::sleep(STEADY / 3);
        two.relay.cut(true);
        two.relay.cut(false);
        two.b.0.linked_to(&two.coordinator.world, "b");
    }
    assert_eq!(pids(shared, "b"), [0; 0]);
    assert_eq!(pid(shared, "a"), Some(first));

    let steady = Instant::now();
    moves(shared, "b", first);
    assert!(steady.elapsed() > STEADY / 2, "moved at once");
}

#[test]
fn a_changed_rule_moves_it_and_one_that_forbids_it_everywhere_stops_it() {
    let two = two(TTL_MS);
    let shared = two.shared.path();
    add(&two.a, &pager(shared, "a", POLITE));
    let first = starts(shared, "a");
    add(&two.b, &pager(shared, "b", POLITE));

    rules(&two.coordinator, &pager_on(r#"{ worker = "b" }"#));
    let second = moves(shared, "b", first);

    rules(&two.coordinator, &pager_on(r#"{ worker = "nowhere" }"#));
    wait(
        || "it runs on though no computer may".into(),
        || (!alive(second)).then_some(()),
    );
    // sleep-ok: nobody starts it in twice the LEASE_TTL
    thread::sleep(2 * ttl());
    assert_eq!(pids(shared, "a"), [first]);
    assert_eq!(pids(shared, "b"), [second]);
}

#[test]
fn a_computer_without_the_program_is_passed_over() {
    let two = two(TTL_MS);
    let shared = two.shared.path();
    let missing = "[plugins.pager]\ncommand = [\"/nonexistent/pager\"]\nruns = \"once\"\n";
    add(&two.a, missing);
    add(&two.b, &pager(shared, "b", POLITE));
    starts(shared, "b");
    // The first grant of all: `a`, enrolled first, never had it.
    let first = wait(|| "b holds nothing".into(), || epoch(&two.b));
    assert_eq!(first, 1);
}

#[test]
fn a_computer_without_a_setting_it_needs_is_passed_over() {
    const NAME: &str = "telegram-group";
    let two = two(TTL_MS);
    let shared = two.shared.path();
    let table = |name: &str| {
        pager(shared, name, POLITE).replace("[plugins.pager]", &format!("[plugins.{NAME}]"))
    };
    add(&two.a, &table("a"));
    let mut set = table("b");
    let effective = toml::from_str(&format!("[plugins.{NAME}]")).unwrap();
    let needs = crate::worker::config_check::lacks(NAME, &effective);
    assert!(!needs.is_empty(), "{NAME} needs no setting");
    for (parts, node) in needs {
        let value = if node.is_table() {
            "{ command = [\"/bin/sh\"] }"
        } else {
            "\"1\""
        };
        set.push_str(&format!("{} = {value}\n", parts.last().unwrap()));
    }
    add(&two.b, &set);
    starts(shared, "b");
    assert_eq!(pids(shared, "a"), [0; 0]);
}

#[test]
fn three_failed_starts_pass_it_on() {
    timers(&[("PLUGIN_RESTART", "100")]);
    let two = two(TTL_MS);
    let shared = two.shared.path();
    add(&two.a, &pager(shared, "a", "exit 1"));
    tried(shared, "a");
    add(&two.b, &pager(shared, "b", POLITE));
    starts(shared, "b");
    assert_eq!(pids(shared, "a").len(), 3);
    never_twice(shared);
}

/// Waits until `name` has tried to start it once.
fn tried(shared: &Path, name: &str) {
    wait(
        || format!("{name} did not try it"),
        || (!pids(shared, name).is_empty()).then_some(()),
    );
}

#[test]
fn turned_off_on_the_holder_the_next_starts_only_once_its_process_has_exited() {
    // The exit outlasts the time an unasked job is kept, within the time the grant gives it.
    const SLOW: &str = "trap 'sleep 5; exit 0' TERM; while :; do sleep 0.05; done";
    let two = two(9000);
    let shared = two.shared.path();
    add(&two.a, &pager(shared, "a", SLOW));
    let first = starts(shared, "a");
    add(&two.b, &pager(shared, "b", POLITE));

    let path = two.a.0.config();
    let config = std::fs::read_to_string(path).unwrap();
    let off = config.replace("runs = \"once\"", "runs = \"once\"\nenabled = false");
    std::fs::write(path, off).unwrap();
    let turned_off = Instant::now();
    two.a.call("config_reload", json!({}));
    moves(shared, "b", first);
    assert!(
        turned_off.elapsed() >= Duration::from_secs(5),
        "it was not slow"
    );
}
