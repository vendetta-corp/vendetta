//! Runs (docs/dev/hosts.md): hosts of a kind a provisioner declares, made for
//! a launch. The provisioner is this test's, in its process: a run it makes is
//! a worker of its own that joins with the code it was given.

mod contained;

use super::*;
use std::collections::BTreeMap;
use vendetta_protocol::rpc::projects::create_after_job;
use vendetta_provision::{
    Call, InProcess, Provisioner, Request, Status,
    host::{HostCall, HostDescription, HostInfo, HostRequest, HostSpec, RunShown},
};

const ID: &str = "git:git.example.dev/team/shop";
const REPOSITORY: &str = "https://git.example.dev/team/shop.git";
const KIND: &str = "svc";

/// What the next `create` does instead of starting a run.
#[derive(Clone, Copy, PartialEq)]
enum Create {
    Works,
    Refused,
    /// Its machine ends before its worker joins.
    Ends,
    /// It waits for a machine: `Fleet::machine` gives it one.
    Queued,
}

/// What a `create` does once its run is up.
type After = Box<dyn FnOnce() -> Result<()> + Send>;

struct Service {
    forge: Arc<Forge>,
    create: Mutex<Create>,
    /// Why no run of the repository can start.
    reason: Mutex<Option<String>>,
    /// Why its runs ended.
    ended: Mutex<Option<String>>,
    specs: Mutex<Vec<HostSpec>>,
    after: Mutex<Option<After>>,
    /// How many of the next `destroy`s fail.
    stays: Mutex<usize>,
    /// Each run, its worker once it joined.
    runs: Mutex<BTreeMap<String, Option<Worker>>>,
}

impl Service {
    /// The machine of `spec`'s run comes up: its worker joins and links.
    fn start(&self, spec: HostSpec) {
        let forge = self.forge.clone();
        let name = spec.name.clone();
        // A thread of no instance: its worker is on a host of its own.
        let worker = thread::spawn(move || {
            let worker = Worker::with_tmux(&spec.name, Some(&forge), |_| String::new());
            // Its checkout, in an open session: how its worker knows it.
            let checkout = worker.0.dir.join("work");
            Forge::clone(&forge, spec.repository.as_ref().unwrap(), &checkout);
            let folder = checkout.to_str().unwrap();
            worker.tmux(&["new-session", "-d", "-c", folder, "sleep 900"]);
            let enroll = &spec.enroll;
            worker
                .0
                .enroll(&enroll.url, &enroll.code, Some(&enroll.worker_name), &[])
                .unwrap();
            worker
        })
        .join()
        .unwrap();
        self.runs.lock().unwrap().insert(name, Some(worker));
    }
}

impl Provisioner for Service {
    fn call(&self, _: Call) -> Result<Value> {
        bail!("It makes no sandboxes")
    }

    fn host(&self, call: HostCall) -> Result<Value> {
        let info = |status| {
            serde_json::from_value::<HostInfo>(json!({ "status": status })).expect("a run's info")
        };
        Ok(match call.request {
            HostRequest::Describe => json!(HostDescription {
                kinds: vec![KIND.into()],
                support: Default::default(),
                run: Some(RunShown {
                    name: "Service run".into(),
                    glyph: "S".into(),
                    svg: r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8"/></svg>"#.into(),
                }),
                max_cpus: 0,
                max_memory: 0,
                budget: Default::default(),
            }),
            HostRequest::Check { repositories } => {
                let reason = self.reason.lock().unwrap().clone();
                let support = json!({"available": reason.is_none(), "reason": reason});
                let its = repositories.into_iter().filter(|url| REPOSITORY.starts_with(url));
                its.map(|url| (url, support.clone())).collect()
            }
            HostRequest::Hosts => {
                let ends = *self.create.lock().unwrap() == Create::Ends;
                let status = if ends {
                    Status::Stopped
                } else {
                    Status::Running
                };
                let mut info = info(status);
                info.reason = self.ended.lock().unwrap().clone();
                let runs = self.runs.lock().unwrap();
                json!(
                    runs.keys()
                        .map(|name| (name.clone(), info.clone()))
                        .collect::<BTreeMap<_, _>>()
                )
            }
            HostRequest::Create { spec } => {
                self.specs.lock().unwrap().push(spec.clone());
                let create = *self.create.lock().unwrap();
                if create == Create::Refused {
                    // As a program that prints what it was given.
                    bail!("no runner took {}", spec.enroll.code);
                }
                self.runs.lock().unwrap().insert(spec.name.clone(), None);
                if create == Create::Works {
                    self.start(spec);
                }
                if let Some(after) = self.after.lock().unwrap().take() {
                    after()?;
                }
                if create == Create::Ends {
                    return Ok(json!({"page": "https://me:hunter2@svc.example/runs/7"}));
                }
                Value::Null
            }
            HostRequest::Destroy { name } => {
                let mut stays = self.stays.lock().unwrap();
                if *stays > 0 {
                    *stays -= 1;
                    bail!("the service did not answer");
                }
                drop(stays);
                let ended = self.runs.lock().unwrap().remove(&name);
                drop(ended);
                Value::Null
            }
            other => bail!("not_supported: {}", other.method()),
        })
    }
}

impl InProcess for Service {
    fn stream(&self, _: Request) -> Result<std::os::unix::net::UnixStream> {
        bail!("It runs no command")
    }
}

/// A coordinator, worker `a` with a checkout of the project, and the service.
struct Fleet {
    /// The computer that serves the fleet's git, linked for as long.
    _git_host: Holder,
    service: Arc<Service>,
    a: Worker,
    coordinator: Coordinator,
}

fn fleet(extra: &[(&str, &str)]) -> Fleet {
    timers(&[
        ("COORDINATOR_POLL", "200"),
        ("LEASE_TTL", "500"),
        ("AGENT_SCAN", "250"),
        ("PROJECT_READ", "500"),
        ("RUN_LOOK", "200"),
        ("RUN_TIDY", "200"),
    ]);
    timers(extra);
    let forge = Arc::new(Forge::new());
    let url = forge.repo("team/shop", &[("README", "shop\n")]);
    let service = Arc::new(Service {
        forge: forge.clone(),
        create: Mutex::new(Create::Works),
        reason: Mutex::new(None),
        ended: Mutex::default(),
        specs: Mutex::default(),
        after: Mutex::default(),
        stays: Mutex::default(),
        runs: Mutex::default(),
    });
    vendetta_provision::install(KIND, service.clone());
    let coordinator = Coordinator::start("");
    let git_host = holder(
        &coordinator,
        "git-host",
        &["git.example.dev"],
        Arc::new(|_, _| None),
    );
    let a = Worker::with_tmux("a", Some(&forge), |dir| {
        format!("[sandboxes]\ncheckouts = {:?}\n", dir.join("projects"))
    });
    a.join(&coordinator, "a");
    let checkout = a.0.dir.join("shop");
    Forge::clone(&forge, &url, &checkout);
    a.owner(
        "create_agent",
        json!({"provider": "fixture", "cwd": checkout}),
    );
    let fleet = Fleet {
        _git_host: git_host,
        service,
        a,
        coordinator,
    };
    wait(
        || format!("a offers a run: {}", fleet.projects()),
        || fleet.place(KIND),
    );
    fleet
}

impl Fleet {
    fn projects(&self) -> Value {
        self.a.call("list_projects", json!({}))
    }

    fn place(&self, name: &str) -> Option<Value> {
        let listed = self.projects();
        let project = listed["projects"]
            .as_array()?
            .iter()
            .find(|p| p["id"] == ID)?;
        let places = project["places"].as_array()?;
        places.iter().find(|place| place["place"] == name).cloned()
    }

    /// A launch as a client makes it: its receipt, and the steps it showed.
    fn launch(
        &self,
        call: impl Fn(&str, Value) -> Result<Value>,
        more: Value,
    ) -> (Result<Value>, Vec<String>) {
        let mut arguments = json!({"provider": "fixture", "project_id": ID});
        let more = more.as_object().unwrap().clone();
        arguments.as_object_mut().unwrap().extend(more);
        let mut steps: Vec<String> = Vec::new();
        let receipt = create_after_job(call, arguments, Duration::from_millis(5), |job| {
            let step = job["step"].as_str().unwrap();
            if steps.last().is_none_or(|last| last != step) {
                steps.push(step.to_owned());
            }
        });
        (receipt, steps)
    }

    /// A launch on `place`, asked once.
    fn ask(&self, place: &str) -> Result<Value> {
        self.a.try_owner(
            "create_agent",
            json!({"provider": "fixture", "project_id": ID, "place": place}),
        )
    }

    fn job(&self, id: &Value) -> Value {
        let mut jobs = self.a.call("jobs", json!({}))["jobs"].take();
        let jobs = jobs.as_array_mut().unwrap();
        jobs.iter_mut().find(|job| job["id"] == *id).unwrap().take()
    }

    fn owner(&self) -> impl Fn(&str, Value) -> Result<Value> {
        |method, params| self.a.try_owner(method, params)
    }

    /// The agents on run `name`, by their folder.
    fn agents(&self, name: &str) -> Vec<Value> {
        let runs = self.service.runs.lock().unwrap();
        let Some(Some(worker)) = runs.get(name) else {
            return Vec::new();
        };
        let checkout = worker.0.dir.join("work");
        let mut agents = worker.call("list_agents", json!({}))["agents"].take();
        let agents = agents.as_array_mut().unwrap();
        agents.retain(|agent| agent["worker"].is_null() && agent["cwd"] == json!(checkout));
        std::mem::take(agents)
    }

    fn agents_become(&self, name: &str, count: usize) {
        wait(
            || format!("{count} agents on {name}: {:?}", self.agents(name)),
            || (self.agents(name).len() == count).then_some(()),
        );
    }

    fn worker(&self, name: &str) -> Option<vendetta_protocol::rpc::coordinator::Worker> {
        let workers = self.coordinator.world.workers().unwrap();
        workers.into_iter().find(|worker| worker.name == name)
    }

    fn made(&self) -> Value {
        self.a.owner("host_list", json!({}))["hosts"].clone()
    }
}

#[test]
fn a_kind_makes_a_run_named_after_its_agent_and_its_name_is_that_run() {
    let fleet = fleet(&[]);
    // Offered as a kind of its own, its words and mark the provisioner's.
    let place = fleet.place(KIND).unwrap();
    assert_eq!(
        (&place["kind"], &place["clonable"]),
        (&json!("run"), &json!(true)),
        "{place}"
    );
    let kinds = fleet.projects()["runs"].clone();
    assert_eq!(kinds[0]["kind"], KIND, "{kinds}");
    assert_eq!(kinds[0]["name"], "Service run", "{kinds}");
    assert!(kinds[0]["png"].as_str().is_some_and(|png| !png.is_empty()));

    // A check makes nothing.
    let checked = fleet.a.owner(
        "create_agent",
        json!({"provider": "fixture", "project_id": ID, "place": KIND, "check_only": true}),
    );
    assert_eq!(
        checked,
        json!({"checked": true, "place": KIND, "run": kinds[0]})
    );
    assert!(fleet.service.specs.lock().unwrap().is_empty());

    let (started, steps) = fleet.launch(
        fleet.owner(),
        json!({"place": KIND, "name": "Fix the login"}),
    );
    let started = started.unwrap();
    assert!(started["process_key"].is_string(), "{started}");
    assert!(steps.contains(&"create".to_owned()), "{steps:?}");
    assert_eq!(steps.last().unwrap(), "linked");
    fleet.agents_become("svc-fix-the-login", 1);
    {
        let specs = fleet.service.specs.lock().unwrap();
        assert_eq!(specs[0].repository.as_deref(), Some(REPOSITORY));
        assert!(specs[0].image.is_empty() && specs[0].cpus == 0, "{specs:?}");
        let kept = std::fs::read_to_string(fleet.a.state().join("hosts/made.json")).unwrap();
        assert!(!kept.contains(&specs[0].enroll.code));
    }

    // A second agent on it, by its name.
    let (second, steps) = fleet.launch(fleet.owner(), json!({"place": "svc-fix-the-login"}));
    assert!(second.unwrap()["process_key"].is_string());
    assert!(steps.is_empty(), "nothing was made: {steps:?}");
    fleet.agents_become("svc-fix-the-login", 2);
    assert_eq!(fleet.service.specs.lock().unwrap().len(), 1);

    // The coordinator shows its kind with it, and offers it no git.
    let run = fleet.worker("svc-fix-the-login").unwrap();
    assert_eq!(run.run.unwrap().name, "Service run");
    let git = |worker: &Worker| worker.status()["proxies"]["git"].clone();
    assert_eq!(git(&fleet.a), json!(["git.example.dev"]));
    {
        let runs = fleet.service.runs.lock().unwrap();
        let told = git(runs["svc-fix-the-login"].as_ref().unwrap());
        assert!(told.as_array().is_none_or(Vec::is_empty), "{told}");
    }

    // Destroyed only once its agents are gone, as any host.
    let busy = fleet
        .a
        .try_owner("host_destroy", json!({"name": "svc-fix-the-login"}));
    assert!(format!("{:#}", busy.unwrap_err()).starts_with("host_busy"));
    let stopped = fleet
        .a
        .try_owner("host_stop", json!({"name": "svc-fix-the-login"}));
    assert!(format!("{:#}", stopped.unwrap_err()).starts_with("not_supported"));
}

#[test]
fn runs_are_made_at_once_and_a_second_agent_waits_for_its_own() {
    let fleet = fleet(&[]);
    *fleet.service.create.lock().unwrap() = Create::Queued;
    let one = fleet.ask("svc-one").unwrap()["job"].take();
    let two = fleet.ask("svc-two").unwrap()["job"].take();
    let mut third = fleet.ask(KIND).unwrap();
    assert_eq!(
        (&third["place"], &third["run"]["kind"]),
        (&json!("svc-shop"), &json!(KIND))
    );
    let third = third["job"].take();
    assert_eq!(
        (&one["target"], &two["target"], &third["target"]),
        (&json!("svc-one"), &json!("svc-two"), &json!("svc-shop"))
    );
    wait(
        || "each is asked for".into(),
        || (fleet.service.specs.lock().unwrap().len() == 3).then_some(()),
    );
    // Each joins with its own code, whichever is up first.
    let specs = fleet.service.specs.lock().unwrap().clone();
    let spec = |name: &str| specs.iter().find(|spec| spec.name == name).unwrap().clone();
    fleet.service.start(spec("svc-two"));
    // Another agent for one, from when it has no machine until its job is done.
    thread::scope(|scope| {
        let starting = scope.spawn(|| fleet.service.start(spec("svc-one")));
        while fleet.job(&one["id"])["state"] == "running" {
            let asked = fleet.ask("svc-one").unwrap();
            // The job may be done by now; the agent is then on the run.
            let follows = asked["job"]["id"] == one["id"];
            assert!(follows || asked["process_key"].is_string(), "{asked}");
        }
        starting.join().unwrap();
    });
    wait(
        || "both are up".into(),
        || {
            let done = [&one, &two].map(|job| fleet.job(&job["id"])["state"] == "done");
            done.iter().all(|done| *done).then_some(())
        },
    );
    assert!(fleet.ask("svc-two").unwrap()["process_key"].is_string());
    assert_eq!(fleet.service.specs.lock().unwrap().len(), 3);
}

#[test]
fn a_manager_makes_a_run_on_another_worker_and_names_it_through_either() {
    let fleet = fleet(&[]);
    let b = Worker::with_tmux("b", Some(&fleet.service.forge), |dir| {
        format!("[sandboxes]\ncheckouts = {:?}\n", dir.join("projects"))
    });
    b.join(&fleet.coordinator, "b");
    wait(
        || format!("b offers a run: {}", fleet.projects()),
        || fleet.place("b/svc"),
    );
    // Checked through a, it says what b would make.
    let checked = fleet.a.owner(
        "create_agent",
        json!({"provider": "fixture", "project_id": ID, "place": "b/svc", "check_only": true}),
    );
    assert_eq!(
        (&checked["place"], &checked["run"]["kind"]),
        (&json!("b/svc"), &json!(KIND))
    );
    let lead = fleet.a.0.start_agent(&fleet.a.0.dir.join("shop"), "lead");
    let (started, steps) = fleet.launch(
        |method, params| fleet.a.0.as_agent(&lead, method, params),
        json!({"place": "b/svc-team"}),
    );
    assert_eq!(started.unwrap()["team"], true);
    assert_eq!(steps.last().unwrap(), "linked");
    fleet.agents_become("svc-team", 1);
    for (place, agents) in [("b/svc-team", 2), ("a/svc-team", 3)] {
        let (started, steps) = fleet.launch(fleet.owner(), json!({ "place": place }));
        assert!(started.unwrap()["process_key"].is_string());
        assert!(steps.is_empty(), "nothing was made: {steps:?}");
        fleet.agents_become("svc-team", agents);
    }
    assert_eq!(fleet.service.specs.lock().unwrap().len(), 1);
}

/// No container can be made here: the program that would is this test's own,
/// which takes no such arguments. The manager hears so from the job itself.
#[test]
fn a_manager_follows_a_container_made_on_another_worker_to_its_end() {
    let fleet = fleet(&[]);
    let b = Worker::with_tmux("b", Some(&fleet.service.forge), |dir| {
        format!("[sandboxes]\ncheckouts = {:?}\n", dir.join("projects"))
    });
    b.join(&fleet.coordinator, "b");
    // Joined, it serves the project's Git: told each time, as joining forgets it once.
    let served = json!({"source": {"hosts": ["git.example.dev"]}, "targets": []});
    let served = serde_json::from_value(served).unwrap();
    wait(
        || format!("b offers its container: {}", fleet.projects()),
        || {
            b.0.run(|| vendetta_people::git_proxy::report(&served).unwrap());
            fleet
                .place("b/shop")
                .filter(|place| place["clonable"] == true)
        },
    );
    let lead = fleet.a.0.start_agent(&fleet.a.0.dir.join("shop"), "lead");
    let (failed, steps) = fleet.launch(
        |method, params| fleet.a.0.as_agent(&lead, method, params),
        json!({"place": "b/shop"}),
    );
    let failed = format!("{:#}", failed.unwrap_err());
    assert!(
        failed.starts_with("Cloning it on b/shop failed: "),
        "{failed}"
    );
    assert!(!steps.is_empty());
}

#[test]
fn a_machine_of_a_failed_create_that_comes_later_cannot_join() {
    let fleet = fleet(&[]);
    *fleet.service.create.lock().unwrap() = Create::Queued;
    *fleet.service.after.lock().unwrap() = Some(Box::new(|| bail!("timed out")));
    let (failed, _) = fleet.launch(fleet.owner(), json!({"place": "svc-x"}));
    assert!(format!("{:#}", failed.unwrap_err()).contains("timed out"));
    assert_eq!(fleet.made(), json!([]));
    let spec = fleet.service.specs.lock().unwrap()[0].clone();
    let start = std::panic::AssertUnwindSafe(|| fleet.service.start(spec));
    assert!(std::panic::catch_unwind(start).is_err(), "its code joined");
    assert!(fleet.worker("svc-x").is_none());
}

#[test]
fn a_run_is_a_place_of_the_projects_it_has_alone() {
    let fleet = fleet(&[]);
    let url = fleet
        .service
        .forge
        .repo("team/other", &[("README", "other\n")]);
    let other = fleet.a.0.dir.join("other");
    Forge::clone(&fleet.service.forge, &url, &other);
    fleet
        .a
        .owner("create_agent", json!({"provider": "fixture", "cwd": other}));
    wait(
        || "the other project is listed".into(),
        || {
            fleet
                .projects()
                .to_string()
                .contains("team/other")
                .then_some(())
        },
    );
    let (started, _) = fleet.launch(fleet.owner(), json!({"place": "svc-x"}));
    started.unwrap();
    let offering = || -> Vec<Value> {
        let listed = fleet.projects();
        let projects = listed["projects"].as_array().unwrap().iter();
        let offers = projects.filter(|project| {
            let mut places = project["places"].as_array().unwrap().iter();
            places.any(|place| place["place"] == "svc-x")
        });
        offers.map(|project| project["id"].clone()).collect()
    };
    let others = [json!("chats"), json!("git:git.example.dev/team/other")];
    wait(
        || format!("its own alone offers it: {:?}", offering()),
        || {
            let offering = offering();
            let its = offering.contains(&json!(ID));
            (its && !others.iter().any(|other| offering.contains(other))).then_some(())
        },
    );
}

/// The runs come back seconds after the worker that made them, each in its
/// own time, after an outage longer than a run may be unlinked.
#[test]
fn an_outage_of_the_coordinator_ends_no_run() {
    let fleet = fleet(&[("RUN_GONE", "1500"), ("RUN_TIDY", "10000")]);
    let names = ["svc-a", "svc-b"];
    for name in names {
        let (started, _) = fleet.launch(fleet.owner(), json!({ "place": name }));
        started.unwrap();
        fleet.agents_become(name, 1);
    }
    for run in fleet.service.runs.lock().unwrap().values() {
        run.as_ref().unwrap().0.instance.set_time_scale(1.0);
    }
    fleet.coordinator.cut();
    // sleep-ok: by then a sweep is due, and nothing may come of it.
    thread::sleep(Duration::from_secs(11));
    fleet.coordinator.restore();
    let linked = |name: &str| {
        let worker = fleet
            .worker(name)
            .unwrap_or_else(|| panic!("{name} was ended"));
        format!("{:?}", worker.state) == "Linked"
    };
    wait(
        || "both are back".into(),
        || names.iter().all(|name| linked(name)).then_some(()),
    );
    // sleep-ok: the next sweep must end none either.
    thread::sleep(Duration::from_secs(11));
    assert!(names.iter().all(|name| linked(name)));
    assert_eq!(fleet.service.runs.lock().unwrap().len(), 2);
}

#[test]
fn a_run_that_could_not_be_ended_is_ended_later() {
    let fleet = fleet(&[("RUN_GONE", "1500")]);
    let ended = |name: &str| {
        wait(
            || format!("{name} is ended everywhere: {}", fleet.made()),
            || {
                let goes_on = fleet.service.runs.lock().unwrap().contains_key(name);
                (!goes_on && fleet.worker(name).is_none() && fleet.made() == json!([]))
                    .then_some(())
            },
        );
    };
    // The service does not answer as a dead one is removed.
    let (started, _) = fleet.launch(fleet.owner(), json!({"place": "svc-died"}));
    started.unwrap();
    *fleet.service.stays.lock().unwrap() = 1;
    {
        let runs = fleet.service.runs.lock().unwrap();
        runs["svc-died"].as_ref().unwrap().0.kill().unwrap();
    }
    ended("svc-died");
    assert_eq!(*fleet.service.stays.lock().unwrap(), 0);

    // The coordinator does not, as one that joined fails.
    thread::scope(|scope| {
        let (up, is_up) = std::sync::mpsc::channel();
        let (go, goes) = std::sync::mpsc::channel();
        *fleet.service.after.lock().unwrap() = Some(Box::new(move || {
            up.send(()).unwrap();
            goes.recv().unwrap();
            bail!("timed out")
        }));
        let asked = scope.spawn(|| fleet.ask("svc-x"));
        is_up.recv().unwrap();
        let job = asked.join().unwrap().unwrap()["job"].take();
        fleet.coordinator.cut();
        wait(
            || "a is unlinked".into(),
            || (fleet.a.status()["state"] != "linked").then_some(()),
        );
        go.send(()).unwrap();
        wait(
            || "it failed".into(),
            || (fleet.job(&job["id"])["state"] == "failed").then_some(()),
        );
    });
    assert_eq!(fleet.made()[0]["name"], "svc-x");
    fleet.coordinator.restore();
    ended("svc-x");
}

#[test]
fn a_manager_makes_a_run_by_name_and_its_agent_joins_the_team() {
    let fleet = fleet(&[]);
    let lead = fleet.a.0.start_agent(&fleet.a.0.dir.join("shop"), "lead");
    let (started, steps) = fleet.launch(
        |method, params| fleet.a.0.as_agent(&lead, method, params),
        json!({"place": "svc-team"}),
    );
    let started = started.unwrap();
    assert_eq!(steps.last().unwrap(), "linked");
    assert_eq!(started["team"], true, "{started}");
    fleet.agents_become("svc-team", 1);
    let made = fleet.made();
    assert_eq!(
        (&made[0]["name"], &made[0]["kind"]),
        (&json!("svc-team"), &json!(KIND)),
        "{made}"
    );
}

#[test]
fn a_run_that_does_not_start_says_why_and_leaves_nothing() {
    let fleet = fleet(&[]);
    // What its provisioner refuses is said before anything is made, and listed.
    *fleet.service.reason.lock().unwrap() = Some("No workflow on main".into());
    let (refused, _) = fleet.launch(fleet.owner(), json!({"place": KIND}));
    // By a code, so that a client knows it may ask again.
    assert_eq!(
        format!("{:#}", refused.unwrap_err()),
        "project_unreachable: No workflow on main"
    );
    let place = fleet.place(KIND).unwrap();
    assert_eq!(
        (&place["clonable"], &place["reason"]),
        (&json!(false), &json!("No workflow on main"))
    );
    *fleet.service.reason.lock().unwrap() = None;

    for (create, ended, why) in [
        (Create::Refused, None, "no runner took CODE"),
        (
            Create::Ends,
            None,
            "svc-x ended before its worker linked: https://svc.example/runs/7",
        ),
        (
            Create::Ends,
            Some("No build is kept:\nupdate it"),
            "svc-x ended before its worker linked: No build is kept: update it. https://svc.example/runs/7",
        ),
    ] {
        *fleet.service.ended.lock().unwrap() = ended.map(str::to_owned);
        *fleet.service.create.lock().unwrap() = create;
        let (failed, _) = fleet.launch(fleet.owner(), json!({"place": "svc-x"}));
        let failed = format!("{:#}", failed.unwrap_err());
        assert!(failed.contains(why), "{failed}");
        assert_eq!(fleet.made(), json!([]));
        assert!(fleet.service.runs.lock().unwrap().is_empty());
    }
    // Its name is free again.
    *fleet.service.create.lock().unwrap() = Create::Works;
    let (started, _) = fleet.launch(fleet.owner(), json!({"place": "svc-x"}));
    started.unwrap();
}

#[test]
fn a_run_that_died_is_removed_and_one_that_left_is_forgotten() {
    let fleet = fleet(&[("RUN_GONE", "1500")]);
    for name in ["svc-died", "svc-left"] {
        fleet
            .launch(fleet.owner(), json!({ "place": name }))
            .0
            .unwrap();
    }
    // One leaves by itself: only its record goes, the run was not cancelled.
    let left = fleet.worker("svc-left").unwrap().id;
    fleet
        .coordinator
        .call("coordinator_remove", json!({ "id": left }));
    wait(
        || format!("svc-left is forgotten: {}", fleet.made()),
        || (fleet.made().as_array().unwrap().len() == 1).then_some(()),
    );
    assert!(fleet.service.runs.lock().unwrap().contains_key("svc-left"));

    // One dies: unlinked a while, it is kept, then removed everywhere.
    {
        let runs = fleet.service.runs.lock().unwrap();
        runs["svc-died"].as_ref().unwrap().0.kill().unwrap();
    }
    wait(
        || "svc-died is removed".into(),
        || {
            let gone = !fleet.service.runs.lock().unwrap().contains_key("svc-died");
            (gone && fleet.worker("svc-died").is_none() && fleet.made() == json!([])).then_some(())
        },
    );
}
