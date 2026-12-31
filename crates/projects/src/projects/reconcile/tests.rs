//! Unit tests for the project-file reconciler.

use super::agents::{listed, listed_run};
use super::files::fetch_change;
use super::fleet::{shared_binding, taken_binding};
use super::launch::{Failed, await_listed, brief_note, closed_since, never_showed};
use super::state::{bind, claim_of, claim_start, cwd_in, record_seen, settle_in, stopped_in};
use super::*;
use std::os::unix::fs::OpenOptionsExt;
use vendetta_protocol::prompt_lines::Own;

#[test]
fn a_failing_fetch_is_said_once_until_it_changes_or_clears() {
    let mut failing = HashMap::new();
    let repo = Path::new("/r/shop");
    let login = || Some("Fetching origin/main: fatal: unable to get password".to_owned());
    assert_eq!(
        fetch_change(&mut failing, repo, login()).as_deref(),
        Some("Project files: /r/shop: Fetching origin/main: fatal: unable to get password")
    );
    assert_eq!(fetch_change(&mut failing, repo, login()), None);
    // Another project fails on its own account.
    assert!(fetch_change(&mut failing, Path::new("/r/blog"), login()).is_some());
    assert!(fetch_change(&mut failing, repo, Some("timed out".into())).is_some());
    assert_eq!(
        fetch_change(&mut failing, repo, None).as_deref(),
        Some("Project files: /r/shop: fetched again")
    );
    assert_eq!(fetch_change(&mut failing, repo, None), None);
    assert!(fetch_change(&mut failing, repo, login()).is_some());
}

#[test]
fn a_brief_not_taken_says_why_in_words() {
    let note = brief_note(Ok(json!({"submitted": false, "reason": "not_foreground"})));
    let why = vendetta_protocol::InputBlockReason::NotForeground.message();
    assert_eq!(note, Some(format!("its brief was not taken: {why}")));
    assert_eq!(brief_note(Ok(json!({"submitted": true}))), None);
}

#[test]
fn a_cwd_in_the_file_is_the_same_folder_in_another_checkout() {
    assert_eq!(cwd_in("/r/shop", "/r/shop", "/m/shop"), "/m/shop");
    assert_eq!(
        cwd_in("/r/shop", "/r/shop/backend", "/m/shop"),
        "/m/shop/backend"
    );
    assert_eq!(cwd_in("/r/shop", "/elsewhere", "/m/shop"), "/elsewhere");
}

fn bound(folder: &str, session: Option<&str>) -> Declared {
    Declared {
        folder: folder.into(),
        id: "a".into(),
        provider: "fixture".into(),
        cwd: folder.into(),
        process_key: None,
        conversation_key: None,
        session_id: session.map(str::to_owned),
        paused: false,
        idle_stopped: false,
        failed: None,
        superseded: false,
        untrusted: false,
        starting: None,
        resuming: false,
        place: None,
        spec: bindings::Spec::default(),
    }
}

#[test]
fn a_start_is_claimed_only_while_the_binding_is_as_seen() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let folder = dir.path().to_str().unwrap().to_owned();
    let status = vendetta_instance::command("git")
        .args(["init", "-q", &folder])
        .output()
        .unwrap();
    assert!(status.status.success());
    let key = file::project_key(&folder).unwrap();
    let trusted = |approved: &[&str]| file::Trust {
        projects: BTreeMap::from([(
            key.clone(),
            file::Trusted {
                trusted_ms: 1,
                approved: approved.iter().map(|item| (*item).to_owned()).collect(),
                versions: Default::default(),
            },
        )]),
    };
    let trust = trusted(&["agent:a"]);
    let seen = bound(&folder, Some("s1"));
    let mut store = bindings::Store {
        agents: vec![seen.clone()],
    };
    // Untrusted or unapproved now, though the pass saw it otherwise.
    assert!(claim_start(&mut store, &seen, 6, &file::Trust::default()).is_none());
    assert!(claim_start(&mut store, &seen, 6, &trusted(&[])).is_none());
    let claimed = claim_start(&mut store, &seen, 7, &trust).unwrap();
    assert_eq!((claimed.starting, claimed.resuming), (Some(7), true));
    let fresh = bound(&folder, None);
    let mut unstarted = bindings::Store {
        agents: vec![fresh.clone()],
    };
    let claimed_fresh = claim_start(&mut unstarted, &fresh, 7, &trust).unwrap();
    assert!(!claimed_fresh.resuming);
    assert!(
        claim_start(&mut store, &seen, 8, &trust).is_none(),
        "already starting"
    );
    // A claim the owner replaced writes nothing back.
    store.agents[0].starting = Some(99);
    assert!(claimed_binding(&mut store, &folder, "a", 7).is_none());
    assert!(claimed_binding(&mut store, &folder, "a", 99).is_some());
    for change in [
        |agent: &mut Declared| agent.paused = true,
        |agent: &mut Declared| agent.session_id = None,
        |agent: &mut Declared| agent.failed = Some(bindings::Failure::new("crash_loop", None)),
        |agent: &mut Declared| agent.untrusted = true,
    ] {
        let mut agent = seen.clone();
        change(&mut agent);
        let mut store = bindings::Store {
            agents: vec![agent],
        };
        assert!(claim_start(&mut store, &seen, 9, &trust).is_none());
        assert!(store.agents[0].starting.is_none());
    }
}

#[test]
fn a_listed_agent_is_recorded_only_while_its_binding_is_as_seen() {
    let seen = bound("/r/shop", Some("s1"));
    let mut store = bindings::Store {
        agents: vec![seen.clone()],
    };
    assert!(record_seen(
        &mut store,
        &seen,
        Some("p1"),
        Some("c1"),
        Some("s1")
    ));
    assert_eq!(store.agents[0].conversation_key.as_deref(), Some("c1"));
    assert_eq!(store.agents[0].process_key.as_deref(), Some("p1"));
    // Deleted, closed, or started again since the listing: as it is now.
    let listed = store.agents[0].clone();
    for change in [
        |agent: &mut Declared| {
            agent.paused = true;
            agent.conversation_key = None;
            agent.process_key = None;
            agent.session_id = None;
        },
        |agent: &mut Declared| agent.paused = true,
        |agent: &mut Declared| agent.starting = Some(9),
    ] {
        let mut agent = listed.clone();
        change(&mut agent);
        let now = agent.clone();
        let mut store = bindings::Store {
            agents: vec![agent],
        };
        assert!(!record_seen(
            &mut store,
            &listed,
            Some("p2"),
            Some("c2"),
            Some("s2")
        ));
        assert_eq!(store.agents[0], now);
    }
}

#[test]
fn a_start_is_given_up_once_the_owner_pauses_it_or_its_claim_ends() {
    let mut claimed = bound("/r/shop", Some("s1"));
    claimed.starting = Some(9);
    let claim = claim_of(&claimed);
    let store = |agent: &Declared| bindings::Store {
        agents: vec![agent.clone()],
    };
    assert!(!stopped_in(&store(&claimed), &claim));
    for change in [
        |agent: &mut Declared| agent.paused = true,
        |agent: &mut Declared| agent.starting = None,
        |agent: &mut Declared| agent.starting = Some(10),
        |agent: &mut Declared| agent.superseded = true,
    ] {
        let mut agent = claimed.clone();
        change(&mut agent);
        assert!(stopped_in(&store(&agent), &claim), "{agent:?}");
    }
}

#[test]
fn a_resume_that_never_showed_is_retried_but_a_fresh_start_never_is() {
    assert!(matches!(
        never_showed(true, anyhow::anyhow!("late")),
        Failed::Certain(_)
    ));
    assert!(matches!(
        never_showed(false, anyhow::anyhow!("late")),
        Failed::Uncertain(_)
    ));
}

#[test]
fn a_resume_its_worker_ended_during_goes_again_but_a_fresh_start_never_does() {
    let settled = |resuming: bool, process: Option<&str>| {
        // A fresh start names its process and conversation before its brief is sent.
        let mut agent = bound("/r/shop", Some("s1"));
        agent.process_key = process.map(str::to_owned);
        agent.starting = Some(7);
        agent.resuming = resuming;
        let mut store = bindings::Store {
            agents: vec![agent],
        };
        settle_in(&mut store, |key| key == "over");
        let agent = store.agents.remove(0);
        assert_eq!(agent.starting, None);
        agent.failed.map(|failed| failed.reason)
    };
    let uncertain = Some("start_uncertain".to_owned());
    assert_eq!(settled(true, Some("over")), None);
    assert_eq!(settled(true, Some("runs")), uncertain);
    assert_eq!(settled(true, None), uncertain);
    assert_eq!(settled(false, Some("over")), uncertain);
}

#[test]
fn a_pass_that_started_an_agent_is_followed_at_once() {
    assert_eq!(next_pass(true), None);
    assert_eq!(next_pass(false), Some(PASS));
}

#[test]
fn a_binding_moves_between_workers_as_each_names_it() {
    let inner = vendetta_protocol::conversation_key("boot", "omp", 7, "11", "session");
    let (a, b) = ("00112233aabbccdd", "ffeeddccbbaa9988");
    let mut on_b = bound("/a/shop", None);
    on_b.conversation_key = vendetta_protocol::worker_key(b, &inner);
    on_b.place = Some(vendetta_agents::agents::bindings::Placed {
        place: "b".into(),
        root: "/b/shop".into(),
        selector: "sandbox = \"b\"".into(),
    });
    let fleet: HashSet<String> = ["b".to_owned()].into();
    let shared = shared_binding(&on_b, a, "a", &fleet).unwrap();
    assert_eq!(shared["folder"], "");
    assert_eq!(shared["place"]["place"], "b");
    // B takes it up as its own: its key unwrapped, on its host.
    let taken = taken_binding(shared, "/b/shop", b, "b").unwrap();
    assert_eq!(taken.folder, "/b/shop");
    assert_eq!(taken.conversation_key.as_deref(), Some(inner.as_str()));
    let placed = taken.place.clone().unwrap();
    assert_eq!(
        (placed.place.as_str(), placed.root.as_str()),
        ("host", "/b/shop")
    );
    // And sent back from B, A reads it as it was.
    let back = shared_binding(&taken, b, "b", &HashSet::new()).unwrap();
    let again = taken_binding(back, "/a/shop", a, "a").unwrap();
    assert_eq!(again.conversation_key, on_b.conversation_key);
    assert_eq!(again.place, on_b.place);
}

#[test]
fn a_closed_run_counts_unless_a_later_one_of_the_same_boot_was_seen() {
    let run =
        |boot: &str, start: u64| vendetta_protocol::process_key(boot, "omp", 7, &start.to_string());
    let closed = |known: Option<String>, last: &str| {
        let mut declared = bound("/a/shop", None);
        declared.process_key = known;
        let entry = json!({"process_key": last, "closed": true});
        closed_since(&declared, &entry).is_some()
    };
    let last = run("second", 5);
    assert!(closed(Some(last.clone()), &last));
    assert!(closed(Some(run("second", 3)), &last));
    // The run known is of before the computer restarted.
    assert!(closed(Some(run("first", 90)), &last));
    assert!(!closed(Some(run("second", 9)), &last));
    // The owner started it since.
    assert!(!closed(None, &last));
}

#[test]
fn a_listing_from_before_a_start_does_not_show_the_closed_run_as_the_started_one() {
    let mut declared = bound("/a/shop", Some("s"));
    declared.conversation_key = Some("talk".into());
    let run = |process: &str| json!({"conversation_key": "talk", "process_key": process});
    let shown = |over: Option<&str>, live: &[Value]| {
        let (found, ending) = listed_run(&declared, over, live);
        let found = found.map(|agent| agent["process_key"].as_str().unwrap().to_owned());
        (found, ending)
    };
    let (first, second) = (Some("first".to_owned()), Some("second".to_owned()));
    assert_eq!(shown(None, &[run("first")]), (first, false));
    // Closed, then started: still listed, it is waited for.
    assert_eq!(shown(Some("first"), &[run("first")]), (None, true));
    assert_eq!(shown(Some("first"), &[]), (None, false));
    let both = [run("first"), run("second")];
    assert_eq!(shown(Some("first"), &both), (second, false));
}

#[test]
fn backoff_grows_and_caps() {
    assert_eq!(backoff(1), Duration::from_secs(5));
    assert_eq!(backoff(2), Duration::from_secs(30));
    assert_eq!(backoff(3), Duration::from_secs(120));
    assert_eq!(backoff(9), Duration::from_secs(600));
}

type Answer = Box<dyn FnMut(bool, &str) -> Result<Value>>;

/// A handle whose calls `answer` answers, told whether each is within a read.
struct SpyHandle {
    in_read: bool,
    answer: Answer,
}

impl vendetta_agents::agents::handle::Handle for SpyHandle {
    fn call(&mut self, name: &str, _arguments: Value) -> Result<Value> {
        (self.answer)(self.in_read, name)
    }
    fn read(&mut self, read: &mut dyn FnMut(&mut dyn vendetta_agents::agents::handle::Handle)) {
        self.in_read = true;
        read(self);
        self.in_read = false;
    }
    fn terminals(&self) -> &vendetta_agents::terminals::terminal::Terminals {
        unreachable!()
    }
    fn auto_delete_view(
        &mut self,
    ) -> Result<(
        Vec<vendetta_protocol::history::Entry>,
        Option<&'static str>,
        String,
    )> {
        unreachable!()
    }
    fn integration_replaced(&mut self, _: &str) -> bool {
        unreachable!()
    }
    fn restart(
        &mut self,
        _: &str,
        _: vendetta_agents::agents::handle::RestartBy,
    ) -> Result<vendetta_protocol::rpc::agents::Restarted> {
        unreachable!()
    }
    fn send_as(
        &mut self,
        _: &str,
        _: &str,
        _: vendetta_protocol::rpc::conversation::Origin,
    ) -> Result<Value> {
        unreachable!()
    }
    fn send_as_worker(&mut self, _: &str, _: &str, _: Own) -> Result<Value> {
        unreachable!()
    }
    fn stop_and_delete(
        &mut self,
        _: &str,
        _: &[Value],
        _: bool,
    ) -> Result<std::result::Result<usize, &'static str>> {
        unreachable!()
    }
    fn tell_master(&mut self, _: &str, _: Own) -> Option<String> {
        unreachable!()
    }
    fn tell_team_update(
        &mut self,
        _: &str,
        _: &str,
        _: &[vendetta_agents::agents::relay::About],
    ) -> Option<String> {
        unreachable!()
    }
    fn tell_elsewhere(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
    ) -> vendetta_agents::agents::relay::Told {
        unreachable!()
    }
}

impl Handle for SpyHandle {
    fn close_idle_declared(
        &mut self,
        _id: &str,
        _activity_key: &str,
    ) -> Result<vendetta_protocol::rpc::agents::ClosedIdle> {
        unreachable!()
    }
    fn create_for(&mut self, _manager: &str, _arguments: Value) -> Result<Value> {
        unreachable!()
    }
}

#[test]
fn await_listed_polls_freshly_while_listed_reuses_scans() {
    vendetta_layers_testing::serve();
    let mut declared = bound("/tmp/no-project", None);
    declared.starting = Some(7);
    bindings::update(|store| {
        store.agents.push(declared);
        Ok(())
    })
    .unwrap();
    let calls = std::rc::Rc::new(std::cell::Cell::new((0, 0)));
    let mut spy = SpyHandle {
        in_read: false,
        answer: Box::new({
            let calls = calls.clone();
            move |in_read, name| {
                assert_eq!(name, "list_agents");
                let (read, direct) = calls.get();
                calls.set(if in_read {
                    (read + 1, direct)
                } else {
                    (read, direct + 1)
                });
                Ok(json!({"agents": [{
                "id": "a1",
                "process_key": "p1",
                "conversation_key": "c1",
                "session_id": "s1",
                }]}))
            }
        }),
    };
    assert_eq!(listed(&mut spy).len(), 1);
    assert_eq!(calls.get(), (1, 0));

    let heartbeat = vendetta_protocol_rt::Heartbeat::new("test", Duration::from_secs(60));
    let found = await_listed(
        &mut spy,
        &|agent| agent["id"] == "a1",
        false,
        false,
        Duration::from_secs(1),
        &("/tmp/no-project".to_owned(), "a".to_owned(), 7),
        &heartbeat,
    )
    .unwrap();
    assert_eq!(found.id, "a1");
    assert_eq!(calls.get(), (1, 1));
}

#[test]
fn a_start_elsewhere_is_claimed_only_once_its_history_was_read() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let folder = folder.to_str().unwrap().to_owned();
    let made = vendetta_instance::command("git")
        .args(["init", "-q", &folder])
        .output()
        .unwrap();
    assert!(made.status.success());
    let trusted = json!({"trusted_ms": 1, "approved": ["agent:a"]});
    let shared = [(file::project_key(&folder).unwrap(), trusted)];
    file::adopt_trust(shared.into_iter().collect()).unwrap();
    let mut declared = bound(&folder, Some("s1"));
    declared.conversation_key = Some("c1".into());
    declared.place = Some(bindings::Placed {
        place: "b".into(),
        root: folder.clone(),
        ..Default::default()
    });
    let store = bindings::update(|store| {
        store.agents.push(declared.clone());
        Ok(store.clone())
    })
    .unwrap();
    let starting = || bindings::store().unwrap().agents[0].starting;
    let mut reconciler = Reconciler::new(PathBuf::new(), Arc::new(|_, _| {}), None);
    reconciler.fleet.insert("b".into());
    let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    reconciler.routed = Some(Box::new(SpyHandle {
        in_read: false,
        answer: Box::new({
            let asked = asked.clone();
            move |_, name| {
                asked
                    .borrow_mut()
                    .push((name.to_owned(), starting().is_some()));
                match (name, asked.borrow().len()) {
                    ("list_history", 1) => anyhow::bail!("worker_unreachable: b"),
                    ("list_history", _) => Ok(json!({"entries": [
                        {"id": "h1", "conversation_key": "c1", "exited": true}
                    ]})),
                    _ => anyhow::bail!("refused"),
                }
            }
        }),
    }));
    let spec = checked_one(&folder, "a", "fixture").agents.remove(0);
    let heartbeat = vendetta_protocol_rt::Heartbeat::new("test", Duration::from_secs(60));
    // A worker that ended while it waited for the answer would leave no start.
    for _ in 0..2 {
        reconciler
            .launch(&declared, &spec, "shop", &store, &heartbeat)
            .unwrap();
    }
    let calls = [
        ("list_history", false),
        ("list_history", false),
        ("resume_agent", true),
    ];
    let calls = calls.map(|(name, claimed)| (name.to_owned(), claimed));
    assert_eq!(*asked.borrow(), calls);
    assert_eq!(bindings::store().unwrap().agents[0].failed, None);
}

/// Its worker left the fleet and joined again: until the fleet names it, the agent waits there.
#[test]
fn a_conversation_another_worker_has_is_never_resumed_here() {
    let mut declared = bound("/a/shop", Some("s1"));
    let inner = vendetta_protocol::conversation_key("boot", "omp", 7, "11", "s1");
    declared.conversation_key = vendetta_protocol::worker_key("ffeeddccbbaa9988", &inner);
    let placed = |place: &str| {
        Some(bindings::Placed {
            place: place.into(),
            root: "/b/shop".into(),
            ..Default::default()
        })
    };
    declared.place = placed("b");
    let reconciler = Reconciler::new(PathBuf::new(), Arc::new(|_, _| {}), None);
    assert!(reconciler.fleet.is_empty());
    assert_eq!(reconciler.away(&declared), Some(("b".into(), false)));
    // This worker's own runs here.
    declared.conversation_key = Some(inner);
    declared.place = placed("host");
    assert_eq!(reconciler.away(&declared), None);
}

fn checked_one(folder: &str, id: &str, provider: &str) -> Checked {
    Checked {
        folder: folder.into(),
        project: "shop".into(),
        note: None,
        agents: vec![file::Agent {
            id: id.into(),
            name: None,
            provider: vendetta_protocol::ProviderId::new(provider).unwrap(),
            model: None,
            effort: None,
            headless: None,
            cwd: folder.into(),
            brief: None,
            manager: false,
            managed_by: None,
            idle_stop: None,
            on: None,
            role: None,
        }],
        schedules: Vec::new(),
        workflows: Vec::new(),
    }
}

fn places_for_test(place: &str, root: &str) -> crate::projects::placement::Places {
    crate::projects::placement::Places {
        candidates: vec![crate::projects::placement::Candidate {
            place: place.into(),
            root: root.into(),
            os: "linux".into(),
            tags: Vec::new(),
            alias: None,
        }],
        default: place.into(),
    }
}

#[test]
fn unreadable_config_leaves_bindings_untouched_until_restored() {
    vendetta_layers_testing::serve();
    let config = vendetta_base::config::default_path();
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "").unwrap();
    let mut cfg = vendetta_base::config::Config::default();
    cfg.placement
        .push(vendetta_base::settings::placement::Rule {
            deny: Some(vendetta_base::settings::placement::Harnesses::One(
                "claude".into(),
            )),
            reason: Some("no".into()),
            ..Default::default()
        });
    vendetta_base::placement::configure(&cfg);

    let folder = "/r/shop";
    let places = places_for_test("shop", folder);
    let checked = checked_one(folder, "ceo", "fixture");
    let mut orig = bound(folder, Some("orig-session"));
    orig.id = "ceo".into();
    orig.conversation_key = Some("conv-orig".into());
    orig.place = Some(bindings::Placed {
        place: "shop".into(),
        root: folder.into(),
        selector: String::new(),
    });
    bindings::update(|store| {
        store.agents.push(orig.clone());
        Ok(())
    })
    .unwrap();

    // Config breaks: bind() must leave existing bindings untouched.
    std::fs::write(&config, "[nonexistent_section]\nunknown = 1\n").unwrap();
    bind(folder, Some(&checked), true, &places, &[]).unwrap();
    let store = bindings::store().unwrap();
    assert_eq!(store.agents.len(), 1);
    assert!(!store.agents[0].superseded);
    assert_eq!(store.agents[0].session_id.as_deref(), Some("orig-session"));

    // Config restored: still the same single binding, no new agents.
    std::fs::write(&config, "").unwrap();
    bind(folder, Some(&checked), true, &places, &[]).unwrap();
    let store = bindings::store().unwrap();
    assert_eq!(store.agents.len(), 1);
    assert!(!store.agents[0].superseded);
    assert_eq!(store.agents[0].session_id.as_deref(), Some("orig-session"));
}

#[test]
fn bind_never_supersedes_alive_agent_when_placement_is_none() {
    vendetta_layers_testing::serve();
    let folder = "/r/shop";
    let checked = checked_one(folder, "a", "fixture");
    let mut orig = bound(folder, Some("s1"));
    orig.conversation_key = Some("c1".into());
    orig.place = Some(bindings::Placed {
        place: "shop".into(),
        root: folder.into(),
        selector: String::new(),
    });
    bindings::update(|store| {
        store.agents.push(orig.clone());
        Ok(())
    })
    .unwrap();

    let empty_places = crate::projects::placement::Places::default();
    let live = [json!({"conversation_key": "c1"})];
    bind(folder, Some(&checked), true, &empty_places, &live).unwrap();

    let store = bindings::store().unwrap();
    assert_eq!(store.agents.len(), 1);
    assert!(!store.agents[0].superseded);
    assert_eq!(store.agents[0].place, orig.place);
    assert_eq!(store.agents[0].session_id.as_deref(), Some("s1"));
}

#[test]
fn bind_reclaims_alive_superseded_binding_instead_of_starting_new() {
    vendetta_layers_testing::serve();
    let folder = "/r/shop";
    let places = places_for_test("shop", folder);
    let checked = checked_one(folder, "a", "fixture");
    let mut orig = bound(folder, Some("s1"));
    orig.conversation_key = Some("c1".into());
    orig.superseded = true;
    orig.place = Some(bindings::Placed {
        place: "shop".into(),
        root: folder.into(),
        selector: String::new(),
    });
    let empty = bound(folder, None);
    bindings::update(|store| {
        store.agents.push(orig);
        store.agents.push(empty);
        Ok(())
    })
    .unwrap();

    let live = [json!({"conversation_key": "c1"})];
    bind(folder, Some(&checked), true, &places, &live).unwrap();

    let store = bindings::store().unwrap();
    assert_eq!(store.agents.len(), 1);
    assert!(!store.agents[0].superseded);
    assert_eq!(store.agents[0].session_id.as_deref(), Some("s1"));
    assert_eq!(store.agents[0].conversation_key.as_deref(), Some("c1"));
}

#[test]
fn only_a_file_that_is_gone_takes_its_workflows_along() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let git = |args: &[&str]| {
        let output = vendetta_instance::command("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    let main = root.join(".git/refs/heads/main");
    let folder = root.to_str().unwrap().to_owned();
    let mut reconciler = Reconciler::new(root.join("unused.sock"), Arc::new(|_, _| {}), None);
    reconciler.roots.insert(folder.clone());
    let mut applied = checked_one(&folder, "a", "fixture");
    applied.workflows.push("careful".into());
    let seen = reconciler.files.entry(folder.clone()).or_default();
    seen.applied = Some(applied);
    let mut workflows = || {
        reconciler.read_files();
        let seen = &reconciler.files[&folder];
        let applied = seen.applied.as_ref().unwrap();
        (applied.workflows.clone(), seen.error.is_some())
    };
    let careful = vec!["careful".to_owned()];
    // No commit is there yet, then one that can't be read.
    assert_eq!(workflows(), (careful.clone(), false));
    std::fs::write(&main, format!("{}\n", "1".repeat(40))).unwrap();
    assert_eq!(workflows(), (careful, true));
    std::fs::remove_file(&main).unwrap();
    git(&["commit", "-q", "--allow-empty", "-m", "no file"]);
    assert_eq!(workflows(), (Vec::new(), false));
}

#[test]
fn a_run_holding_the_schedules_holds_up_no_pass_and_loses_none() {
    vendetta_layers_testing::serve();
    let instance = vendetta_instance::Instance::new("held");
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    for name in ["HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME"] {
        instance.set_var(name, &home);
    }
    instance.set_var("VENDETTA_TEST_SCHEDULE_LOCK_MS", "1000");
    instance.run(|| {
        let file = "[schedules.daily]\ncron = \"0 9 * * *\"\nprompt = \"Go\"\n";
        // More projects than the pass could wait for one by one.
        let folders: Vec<String> = (0..8)
            .map(|at| {
                let folder = home.join(format!("shop{at}"));
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join("vendetta.toml"), file).unwrap();
                for args in [
                    &["init", "-q", "-b", "main"][..],
                    &["add", "vendetta.toml"],
                    &["commit", "-q", "-m", "schedule"],
                ] {
                    let made = vendetta_instance::command("git")
                        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                        .args(args)
                        .current_dir(&folder)
                        .env("GIT_CONFIG_NOSYSTEM", "1")
                        .env("GIT_CONFIG_GLOBAL", "/dev/null")
                        .output()
                        .unwrap();
                    assert!(made.status.success(), "{args:?}: {made:?}");
                }
                folder.to_str().unwrap().to_owned()
            })
            .collect();
        // Its versions kept, as at any restart: only the held lock makes the
        // next pass read the files again.
        let trusted = json!({
            "trusted_ms": 1,
            "approved": ["schedule:daily"],
            "versions": file::versions_in(file),
        });
        let shared = folders
            .iter()
            .map(|folder| (file::project_key(folder).unwrap(), trusted.clone()));
        file::adopt_trust(shared.collect()).unwrap();
        let mut reconciler = Reconciler::new(home.join("unused.sock"), Arc::new(|_, _| {}), None);
        // Its projects are found already.
        reconciler.roots = folders.iter().cloned().collect();
        reconciler.roots_at = Some(Instant::now());
        reconciler.last_trust = Some(file::trust().unwrap());
        let heartbeat = vendetta_protocol_rt::Heartbeat::new("test", Duration::from_secs(60));
        let kept = || vendetta_scheduler::records().unwrap().len();
        assert_eq!(kept(), 0);

        let state = vendetta_protocol_rt::state_directory().join("schedules/state.lock");
        let run = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(state)
            .unwrap();
        run.lock().unwrap();
        let (passed, held) = std::sync::mpsc::channel::<()>();
        // The run ends once the pass is over; long after the bound in any case.
        let run = std::thread::spawn(move || {
            let in_time = held.recv_timeout(Duration::from_secs(6)).is_ok();
            drop(run);
            in_time
        });
        reconciler.pass(&heartbeat).unwrap();
        let _ = passed.send(());
        assert!(run.join().unwrap(), "the pass waited for the run");
        assert_eq!(kept(), 0);
        // The very next pass, not the next time the files are due.
        reconciler.pass(&heartbeat).unwrap();
        assert_eq!(kept(), folders.len());
    });
}
