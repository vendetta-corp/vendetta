//! Runs made, waited for, and ended against a provisioner and a coordinator in
//! this test's process: no worker of a run is started, the test says when one
//! joined.

use super::*;
use std::{
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use vendetta_base::{
    link::{Calls, Handler, Lines, Link, set_link, wire::Line},
    park::Pool,
};
use vendetta_link::Side;
use vendetta_provision::{
    Call, InProcess, Provisioner, Request,
    host::{HostCall, RunShown},
};

const REPOSITORY: &str = "https://git.example.dev/team/shop";

#[test]
fn a_run_is_named_after_its_agent_and_apart_from_the_others() {
    let name = |words: &str, taken: &[&str]| free_name("svc", words, |n| taken.contains(&n));
    assert_eq!(name("Fix the Login!", &[]), "svc-fix-the-login");
    assert_eq!(name("shop", &["svc-shop", "svc-shop-2"]), "svc-shop-3");
    assert_eq!(name("Поправи", &[]), "svc-agent");
    let long = name(&"word ".repeat(40), &[]);
    assert!(super::super::valid_name(&long), "{long}");
}

#[test]
fn only_a_run_whose_worker_is_gone_is_removed() {
    let gone = Duration::from_secs(600);
    let worker = |linked, unlinked_ms| ProvisionedWorker {
        id: "w1".into(),
        name: "svc-a".into(),
        linked,
        unlinked_ms,
    };
    let joined = made::Made {
        worker_id: Some("w1".into()),
        kind: "svc".into(),
        ..Default::default()
    };
    let unjoined = made::Made {
        worker_id: None,
        ..joined.clone()
    };
    let act = |made: &made::Made, workers: &[_], now| super::act("svc-a", made, workers, gone, now);
    assert_eq!(act(&joined, &[worker(true, 0)], 0), Act::Keep);
    assert_eq!(act(&joined, &[worker(false, 599_999)], 0), Act::Keep);
    assert_eq!(act(&joined, &[worker(false, 600_000)], 0), Act::Gone);
    assert_eq!(act(&joined, &[], 0), Act::Forget);
    // Cut off as it was made: its worker may still join, for as long as its code lives.
    assert_eq!(act(&unjoined, &[], 599_999), Act::Keep);
    assert_eq!(act(&unjoined, &[], 600_000), Act::Remove);
    assert_eq!(
        act(&unjoined, &[worker(true, 0)], 0),
        Act::Adopt("w1".into())
    );
    // One that could not be ended is, whatever its worker does.
    let ending = made::Made {
        ending: true,
        ..joined
    };
    assert_eq!(act(&ending, &[worker(true, 0)], 0), Act::Remove);
    assert_eq!(act(&ending, &[], 0), Act::Remove);
}

/// The service and the coordinator behind this worker's link.
#[derive(Default)]
struct World {
    /// What was asked of either that changes something, in order.
    asked: Mutex<Vec<String>>,
    specs: Mutex<Vec<HostSpec>>,
    runs: Mutex<BTreeSet<String>>,
    /// Those of them the service lists as stopped.
    stopped: Mutex<BTreeSet<String>>,
    /// The workers that say an agent runs on them.
    busy: Mutex<BTreeSet<String>>,
    workers: Mutex<Vec<ProvisionedWorker>>,
    /// `create` prints what it was given and fails, once.
    refuses: AtomicBool,
    /// Its worker joined by then.
    joined: AtomicBool,
    /// How many of the next `destroy`s fail.
    stays: AtomicUsize,
    /// The service cannot be reached.
    away: AtomicBool,
    /// Why no run can start.
    reason: Mutex<Option<String>>,
    checks: AtomicUsize,
    /// This worker links again as the next `destroy` runs.
    returns: Mutex<Option<&'static str>>,
    /// `describe` takes until the lock is let go.
    describing: Mutex<()>,
}

impl World {
    /// The coordinator's answers.
    fn coordinator(&self, method: &str, params: &Value) -> Result<Value> {
        let name = || params["name"].as_str().unwrap().to_owned();
        Ok(match method {
            "coordinator_invite_for" => {
                json!({"code": format!("CODE-OF-{}", name()), "expires_ms": 0})
            }
            "coordinator_provisioned" => json!({"workers": *self.workers.lock().unwrap()}),
            "list_workers" => {
                let workers = self.workers.lock().unwrap();
                let listed = workers.iter().map(|w| json!({"id": w.id, "name": w.name}));
                json!({"workers": listed.collect::<Vec<_>>()})
            }
            "coordinator_remove_provisioned" => {
                let mut workers = self.workers.lock().unwrap();
                workers.retain(|worker| params["id"] != worker.id.as_str());
                self.asked.lock().unwrap().push("leave".into());
                json!({})
            }
            "fleet_list" => {
                let busy = self.busy.lock().unwrap();
                let listed = busy.iter().map(|name| {
                    json!({"id": format!("id-{name}"),
                        "result": {"agents": [{"title": "fix the build"}]}})
                });
                json!({"workers": listed.collect::<Vec<_>>()})
            }
            "coordinator_cancel_invite" => {
                let cancel = format!("cancel {}", name());
                self.asked.lock().unwrap().push(cancel);
                json!({})
            }
            "fleet_call" => json!({"checked": true, "checkout": "/work"}),
            other => bail!("Not asked of a coordinator here: {other}"),
        })
    }

    /// The worker of run `name` joins and links.
    fn joins(&self, name: &str) {
        self.workers.lock().unwrap().push(ProvisionedWorker {
            id: format!("id-{name}"),
            name: name.into(),
            linked: true,
            unlinked_ms: 0,
        });
    }

    /// Worker `name` links again, or has not been for longer than [`GONE`].
    fn link(&self, name: &str, linked: bool) {
        let mut workers = self.workers.lock().unwrap();
        let worker = workers.iter_mut().find(|w| w.name == name).unwrap();
        worker.linked = linked;
        worker.unlinked_ms = if linked { 0 } else { 700_000 };
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

impl Provisioner for World {
    fn call(&self, _: Call) -> Result<Value> {
        bail!("It makes no sandboxes")
    }

    fn host(&self, call: HostCall) -> Result<Value> {
        Ok(match call.request {
            HostRequest::Describe => {
                drop(self.describing.lock().unwrap());
                let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8"/></svg>"#;
                json!({"kinds": ["svc"], "run": RunShown {
                    name: "Service run".into(), glyph: "S".into(), svg: svg.into(),
                }})
            }
            HostRequest::Check { repositories } => {
                self.checks.fetch_add(1, Ordering::AcqRel);
                let reason = self.reason.lock().unwrap().clone();
                let support = json!({"available": reason.is_none(), "reason": reason});
                let all = repositories.into_iter().map(|url| (url, support.clone()));
                Value::Object(all.collect())
            }
            HostRequest::Hosts => {
                ensure!(
                    !self.away.load(Ordering::Acquire),
                    "no route to the service"
                );
                let runs = self.runs.lock().unwrap();
                let stopped = self.stopped.lock().unwrap();
                let listed = runs.iter().map(|name| {
                    let over = stopped.contains(name);
                    let status = if over { "stopped" } else { "running" };
                    (name.clone(), json!({"status": status}))
                });
                Value::Object(listed.collect())
            }
            HostRequest::Create { spec } => {
                let code = spec.enroll.code.clone();
                self.runs.lock().unwrap().insert(spec.name.clone());
                if self.joined.load(Ordering::Acquire) {
                    self.joins(&spec.name);
                }
                self.specs.lock().unwrap().push(spec);
                if self.refuses.swap(false, Ordering::AcqRel) {
                    bail!(
                        "\u{1b}[31mno runner\ntook {code} of https://me:hunter2@git.example.dev{}",
                        "x".repeat(9000)
                    );
                }
                Value::Null
            }
            HostRequest::Destroy { name } => {
                if let Some(worker) = self.returns.lock().unwrap().take() {
                    self.link(worker, true);
                }
                let left = |left: usize| left.checked_sub(1);
                if self
                    .stays
                    .try_update(Ordering::AcqRel, Ordering::Acquire, left)
                    .is_ok()
                {
                    bail!("the service did not answer");
                }
                self.asked.lock().unwrap().push(format!("destroy {name}"));
                self.runs.lock().unwrap().remove(&name);
                Value::Null
            }
            other => bail!("not_supported: {}", other.method()),
        })
    }
}

impl InProcess for World {
    fn stream(&self, _: Request) -> Result<UnixStream> {
        bail!("It runs no command")
    }
}

fn pump(lines: Lines, to: Arc<Link>) {
    vendetta_instance::spawn(move || {
        while !to.closed() {
            match lines.try_recv() {
                Some(line) => drop(to.received(Line::parse(&line).unwrap())),
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    });
}

/// Runs `test` as a worker linked to a coordinator, with kind `svc` installed.
fn linked(test: impl FnOnce(&Arc<World>)) {
    let root = tempfile::tempdir().unwrap();
    let world = Arc::new(World::default());
    vendetta_provision::install("svc", world.clone());
    let instance = vendetta_instance::Instance::new("worker");
    instance.set_var("XDG_STATE_HOME", root.path().join("state"));
    instance.set_var("XDG_CONFIG_HOME", root.path().join("config"));
    let config = root.path().join("config/vendetta");
    std::fs::create_dir_all(&config).unwrap();
    let url = "[coordinator]\nurl = \"https://c.example.dev\"\n";
    std::fs::write(config.join("config.toml"), url).unwrap();
    instance.run(|| {
        let enrolled = vendetta_base::enrollment::directory();
        std::fs::create_dir_all(&enrolled).unwrap();
        let enrollment = json!({"worker_id": "me", "token": "t"});
        std::fs::write(enrolled.join("enrollment.json"), enrollment.to_string()).unwrap();
        link_up(&world);
        test(&world);
        set_link(None);
    });
}

/// This worker's link comes up, anew when it had one.
fn link_up(world: &Arc<World>) {
    let pool = |name| {
        let beat = Duration::from_millis(2);
        Pool::new(name, Duration::from_secs(1), 0, 4, beat, 16, false)
    };
    let calls = Calls::start("test calls", pool("test reading"), pool("test answering")).unwrap();
    let answers = world.clone();
    let handler: Arc<Handler> =
        Arc::new(move |method: &str, params: Value| answers.coordinator(method, &params));
    let end = |side| {
        let (calls, handler) = (calls.clone(), handler.clone());
        let accept = move || {
            let (near, far) = UnixStream::pair()?;
            calls.serve(far, handler.clone())?;
            Ok(near)
        };
        Link::new(side, Box::new(accept), Box::new(|_| {}))
    };
    let (worker, to_coordinator) = end(Side::Dialer);
    let (coordinator, to_worker) = end(Side::Listener);
    pump(to_coordinator, coordinator);
    pump(to_worker, worker.clone());
    set_link(Some(worker));
}

/// Sweeps, and again a minute later.
fn sweep_twice() {
    tidy().unwrap();
    minute_later();
    tidy().unwrap();
}

/// A minute passes for what the sweep found gone.
fn minute_later() {
    for since in SEEN.lock().unwrap().since.values_mut() {
        *since -= Duration::from_secs(60);
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn new_run(name: Option<&str>) -> Result<Job> {
    make(New {
        kind: &parse("svc").unwrap().0,
        name: name.map(str::to_owned),
        words: "Fix it",
        repository: REPOSITORY.into(),
        project: Some("git:git.example.dev/team/shop".into()),
    })
}

fn records() -> made::Records {
    made::read(&vendetta_protocol_rt::state_directory()).unwrap()
}

fn ended(job: &Job) -> Job {
    let now = || jobs::get(&job.id).unwrap();
    until("the job ends", || now().state != State::Running);
    now()
}

#[test]
fn runs_are_made_at_once_each_with_its_own_code() {
    linked(|world| {
        let one = new_run(Some("svc-one")).unwrap();
        let two = new_run(None).unwrap();
        let three = new_run(None).unwrap();
        assert_eq!(
            (&*two.target, &*three.target),
            ("svc-fix-it", "svc-fix-it-2")
        );
        // Asked again while it is made, even with its worker up, it is waited for.
        until("each is asked for", || {
            world.specs.lock().unwrap().len() == 3
        });
        assert_eq!(new_run(Some("svc-one")).unwrap().id, one.id);
        assert!(makes("svc-one").unwrap());
        for spec in world.specs.lock().unwrap().iter() {
            assert_eq!(spec.enroll.code, format!("CODE-OF-{}", spec.name));
            assert_eq!(spec.version.as_deref(), RELEASE);
            let commit = REVISION.filter(|_| RELEASE.is_none());
            assert_eq!(spec.commit.as_deref(), commit);
        }
        let state = vendetta_protocol_rt::state_directory();
        let kept = std::fs::read_to_string(state.join("hosts/made.json")).unwrap();
        assert!(
            kept.contains("svc-fix-it-2") && !kept.contains("CODE"),
            "{kept}"
        );

        world.joins("svc-one");
        assert_eq!(ended(&one).state, State::Done);
        assert_eq!(
            records()["svc-one"].worker_id.as_deref(),
            Some("id-svc-one")
        );
        assert!(!makes("svc-one").unwrap(), "a launch goes to its worker");
        assert!(making(&two.target).is_some(), "the others go on");
    });
}

#[test]
fn a_run_that_failed_leaves_nothing_or_what_the_sweep_ends() {
    linked(|world| {
        world.refuses.store(true, Ordering::Release);
        let failed = ended(&new_run(Some("svc-x")).unwrap());
        let error = failed.error.unwrap();
        assert!(error.contains("no runner took CODE of"), "{error}");
        let hidden = ["CODE-OF", "hunter2", "\u{1b}", "\n"];
        assert!(!hidden.iter().any(|text| error.contains(text)), "{error}");
        assert!(error.chars().count() <= WORDS + 1, "{}", error.len());
        assert_eq!(world.asked(), ["cancel svc-x", "destroy svc-x"]);
        assert!(records().is_empty());

        // Its worker had joined, and it cannot be ended at once.
        world.refuses.store(true, Ordering::Release);
        world.joined.store(true, Ordering::Release);
        world.stays.store(1, Ordering::Release);
        let failed = ended(&new_run(Some("svc-y")).unwrap());
        assert!(failed.error.unwrap().contains("no runner took"));
        assert!(records()["svc-y"].ending);
        assert!(world.runs.lock().unwrap().contains("svc-y"));
        tidy().unwrap();
        // Its code and the run first, so that no machine of it joins again.
        let twice = ["cancel svc-y", "cancel svc-y", "destroy svc-y", "leave"];
        assert_eq!(world.asked(), twice);
        assert!(records().is_empty() && world.workers.lock().unwrap().is_empty());
    });
}

#[test]
fn a_provisioners_words_are_cut_and_no_listing_waits_for_them() {
    linked(|world| {
        // One that hangs holds up no listing, which hears of its kind later.
        let hung = world.describing.lock().unwrap();
        assert_eq!(kinds(), []);
        drop(hung);
        until("it is described", || !kinds().is_empty());
        let svc = kinds().remove(0);

        assert_eq!(offer(&svc, REPOSITORY), None);
        *world.reason.lock().unwrap() = Some(format!(
            "\u{1b}]0;owned\u{7}\nNo workflow {}",
            "x".repeat(200_000)
        ));
        refresh();
        until("it is checked", || {
            let known = KNOWN.lock().unwrap();
            !known.asking && !known.checked.is_empty()
        });
        let reason = offer(&svc, REPOSITORY).unwrap().reason.unwrap();
        assert!(reason.starts_with("]0;owned No workflow x"), "{reason}");
        assert_eq!(reason.chars().count(), WORDS + 1);
        let refused = check(&svc, REPOSITORY).unwrap_err().to_string();
        assert_eq!(refused, reason);

        // A listing asks again after 10 minutes, a launch each time.
        assert_eq!(world.checks.load(Ordering::Acquire), 2);
        let known = KNOWN.lock().unwrap();
        let wanted = known.wanted.len();
        let (until, _) = known.checked.values().next().unwrap();
        assert!(wanted == 0 && *until > Instant::now() + Duration::from_secs(9 * 60));
        drop(known);
        *world.reason.lock().unwrap() = None;
        check(&svc, REPOSITORY).unwrap();
    });
}

#[test]
fn a_new_runs_name_is_a_hosts() {
    let svc = RunKind {
        kind: "svc".into(),
        name: "Service run".into(),
        ..RunKind::default()
    };
    let named = |place: &str| parse_in(std::slice::from_ref(&svc), place).map(|(_, name)| name);
    assert_eq!(named("svc"), Some(None));
    assert_eq!(named("svc-x"), Some(Some("svc-x".into())));
    for other in ["svcs", "sv", "svc-a/b"] {
        assert_eq!(named(other), None, "{other}");
    }
    for odd in ["svc-Fix_Login", "svc-", &format!("svc-{}", "x".repeat(60))] {
        assert!(named(odd).is_some());
        let refused = check_name(&svc, odd).unwrap_err().to_string();
        assert!(refused.contains("NAME of a-z, 0-9 and '-'"), "{refused}");
    }
    check_name(&svc, "svc-fix-login").unwrap();
}

/// Makes runs `names`, each up and linked.
fn up(world: &World, names: &[&str]) {
    world.joined.store(true, Ordering::Release);
    for name in names {
        let made = ended(&new_run(Some(name)).unwrap());
        assert_eq!(made.state, State::Done, "{:?}", made.error);
    }
}

#[test]
fn a_run_that_links_again_is_never_ended_by_the_sweep() {
    linked(|world| {
        up(world, &["svc-a", "svc-b"]);
        // One is back while the sweep still ends the other.
        world.link("svc-a", false);
        world.link("svc-b", false);
        *world.returns.lock().unwrap() = Some("svc-b");
        sweep_twice();
        assert_eq!(world.asked(), ["cancel svc-a", "destroy svc-a", "leave"]);
        assert!(records().contains_key("svc-b"));
        // Or after it could not be ended.
        world.link("svc-b", false);
        world.stays.store(1, Ordering::Release);
        sweep_twice();
        world.link("svc-b", true);
        world.asked();
        tidy().unwrap();
        assert_eq!(world.asked(), [""; 0]);
        // The owner's own destroy goes on, whatever its worker does.
        world.stays.store(1, Ordering::Release);
        let failed = ended(&super::super::destroy("svc-b").unwrap());
        assert_eq!(failed.state, State::Failed);
        tidy().unwrap();
        assert!(records().is_empty());
    });
}

#[test]
fn a_run_whose_plugin_is_gone_is_cleared_by_the_owner() {
    linked(|world| {
        let state = vendetta_protocol_rt::state_directory();
        let record = made::Made {
            kind: "gone".into(),
            worker_id: Some("id-gone-x".into()),
            ..made::Made::default()
        };
        made::update(&state, |records| {
            records.insert("gone-x".into(), record);
            Ok(())
        })
        .unwrap();
        world.joins("gone-x");
        world.link("gone-x", false);
        // The sweep cannot end it, and says so once.
        assert!(tidy().is_ok() && tidy().is_ok());
        assert!(records().contains_key("gone-x"));
        assert_eq!(FAILING.lock().unwrap().len(), 1);
        world.asked();
        let job = super::super::destroy("gone-x").unwrap();
        assert!(job.title.as_ref().unwrap().contains("may go on"), "{job:?}");
        let job = ended(&job);
        assert_eq!(job.state, State::Done, "{:?}", job.error);
        assert_eq!(world.asked(), ["cancel gone-x", "leave"]);
        assert!(records().is_empty());
    });
}

#[test]
fn a_launch_elsewhere_never_waits_for_a_plugin() {
    linked(|world| {
        let hung = world.describing.lock().unwrap();
        let (said, answer) = std::sync::mpsc::channel();
        vendetta_instance::spawn(move || said.send(parse("lab").is_some()));
        let answer = answer.recv_timeout(Duration::from_secs(4));
        drop(hung);
        assert_eq!(answer, Ok(false));
        assert!(parse("svc-x").is_some(), "its own is asked");
    });
}

#[test]
fn a_new_run_is_named_apart_from_the_sandboxes() {
    linked(|_| {
        let sandboxes = vendetta_protocol_rt::state_directory().join("sandboxes");
        vendetta_protocol_rt::private_state_directory(&sandboxes).unwrap();
        let made = json!({"svc-fix-it": {"repo": "/r", "origin": "existing", "created_ms": 0}});
        let file = sandboxes.join("projects.json");
        vendetta_protocol_rt::write_private(&file, made.to_string().as_bytes()).unwrap();
        assert_eq!(new_run(None).unwrap().target, "svc-fix-it-2");
    });
}

#[test]
fn an_outage_ends_no_run_that_comes_back() {
    linked(|world| {
        up(world, &["svc-a", "svc-b"]);
        let nothing = || assert_eq!(world.asked(), [""; 0]);
        world.link("svc-a", false);
        world.link("svc-b", false);
        // Once is not enough, nor twice within a minute.
        assert!(tidy().is_ok() && tidy().is_ok());
        nothing();
        // The coordinator was away: found gone before then counts no more.
        minute_later();
        link_up(world);
        tidy().unwrap();
        nothing();
        world.link("svc-a", true);
        minute_later();
        tidy().unwrap();
        assert_eq!(world.asked(), ["cancel svc-b", "destroy svc-b", "leave"]);

        // The service was, the coordinator beside this worker.
        world.link("svc-a", false);
        tidy().unwrap();
        minute_later();
        world.away.store(true, Ordering::Release);
        tidy().unwrap();
        world.away.store(false, Ordering::Release);
        tidy().unwrap();
        nothing();
        // It went as the run was being ended.
        minute_later();
        world.stays.store(1, Ordering::Release);
        tidy().unwrap();
        assert_eq!(world.asked(), ["cancel svc-a"]);
        tidy().unwrap();
        nothing();
        world.link("svc-a", true);
        minute_later();
        tidy().unwrap();
        nothing();
        assert!(records().contains_key("svc-a"));
    });
}

/// Makes runs whose workers stay linked, each with an agent: `svc-gone` is not
/// at its service any more, `svc-over` stopped there, `svc-on` goes on.
fn over_and_linked(world: &World) {
    let names = ["svc-gone", "svc-on", "svc-over"];
    up(world, &names);
    world.busy.lock().unwrap().extend(names.map(str::to_owned));
    world.runs.lock().unwrap().remove("svc-gone");
    world.stopped.lock().unwrap().insert("svc-over".into());
}

#[test]
fn the_sweep_ends_a_run_that_is_over_whatever_its_worker_says() {
    linked(|world| {
        over_and_linked(world);
        let nothing = || assert_eq!(world.asked(), [""; 0]);
        // Once is not enough, nor twice within a minute.
        assert!(tidy().is_ok() && tidy().is_ok());
        nothing();
        // A service that does not answer ends none, and starts it over.
        minute_later();
        world.away.store(true, Ordering::Release);
        tidy().unwrap();
        world.away.store(false, Ordering::Release);
        tidy().unwrap();
        nothing();
        minute_later();
        tidy().unwrap();
        let ended = |name: &str| [format!("cancel {name}"), format!("destroy {name}")];
        let [gone, over] = ["svc-gone", "svc-over"].map(ended);
        let leave = || ["leave".to_owned()];
        assert_eq!(
            world.asked(),
            [&gone[..], &leave(), &over[..], &leave()].concat()
        );
        assert_eq!(records().into_keys().collect::<Vec<_>>(), ["svc-on"]);
        assert_eq!(world.workers.lock().unwrap().len(), 1);
        sweep_twice();
        nothing();
    });
}

#[test]
fn a_worker_gone_once_and_a_run_over_once_end_nothing() {
    linked(|world| {
        up(world, &["svc-a"]);
        world.link("svc-a", false);
        tidy().unwrap();
        minute_later();
        world.link("svc-a", true);
        world.stopped.lock().unwrap().insert("svc-a".into());
        tidy().unwrap();
        assert_eq!(world.asked(), [""; 0]);
        minute_later();
        tidy().unwrap();
        assert!(records().is_empty());
    });
}

#[test]
fn the_owner_ends_a_run_that_is_over_whatever_its_worker_says() {
    linked(|world| {
        over_and_linked(world);
        let refused = |name| super::super::destroy(name).unwrap_err().to_string();
        let busy = "host_busy: agents run on svc-on: fix the build. Stop them first, or \
                    cancel it at its service: it is removed within about two minutes";
        assert_eq!(refused("svc-on"), busy);
        world.away.store(true, Ordering::Release);
        assert!(refused("svc-over").starts_with("host_busy: agents run on svc-over"));
        world.away.store(false, Ordering::Release);
        assert_eq!(world.asked(), [""; 0]);
        for name in ["svc-gone", "svc-over"] {
            let job = ended(&super::super::destroy(name).unwrap());
            assert_eq!(job.state, State::Done, "{:?}", job.error);
        }
        assert_eq!(records().into_keys().collect::<Vec<_>>(), ["svc-on"]);
        assert_eq!(world.workers.lock().unwrap().len(), 1);
    });
}

#[test]
fn a_maker_that_left_its_coordinator_ends_its_runs() {
    linked(|world| {
        up(world, &["svc-x"]);
        set_link(None);
        // Away only: its worker is still to be removed there.
        let failed = ended(&super::super::destroy("svc-x").unwrap());
        assert_eq!(failed.state, State::Failed);
        assert!(records()["svc-x"].ending);
        let enrolled = vendetta_base::enrollment::directory().join("enrollment.json");
        std::fs::remove_file(enrolled).unwrap();
        let job = ended(&super::super::destroy("svc-x").unwrap());
        assert_eq!(job.state, State::Done, "{:?}", job.error);
        assert_eq!(world.asked(), ["destroy svc-x", "destroy svc-x"]);
        assert!(records().is_empty());
    });
}
