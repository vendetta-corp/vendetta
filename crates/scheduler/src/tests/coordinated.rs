//! The scheduler with a coordinator: a cache it changes there first, runs
//! only on the target, and claims told at the target's epoch.
use super::*;
use std::cell::{Cell, RefCell};

/// Worker `a` with a stand-in coordinator: commits answer with each record
/// targeted at `a` (epoch 1); claims answer as `claims` says.
struct Coordinated {
    reachable: Cell<bool>,
    stale: Cell<bool>,
    committed: RefCell<Vec<Change>>,
    claimed: RefCell<Vec<Record>>,
}

impl Coordinated {
    fn new() -> Self {
        Self {
            reachable: Cell::new(true),
            stale: Cell::new(false),
            committed: RefCell::default(),
            claimed: RefCell::default(),
        }
    }
}

fn on(worker: &str, epoch: u64) -> Option<Target> {
    Some(Target {
        worker: worker.into(),
        epoch,
        place: None,
    })
}

impl Agents for Coordinated {
    fn knows_harness(&self, provider: &str) -> bool {
        Fake.knows_harness(provider)
    }
    fn capabilities(&self, provider: &str) -> Capabilities {
        Fake.capabilities(provider)
    }
    fn while_starting(
        &self,
        provider: &str,
        attempt: &mut dyn FnMut() -> Result<Capabilities>,
    ) -> Result<Capabilities> {
        Fake.while_starting(provider, attempt)
    }
    fn default_provider(&self) -> Result<String> {
        Fake.default_provider()
    }
    fn session_file_of(&self, provider: &str, session_id: &str) -> Option<String> {
        Fake.session_file_of(provider, session_id)
    }
    fn conversation_deleted(&self, provider: &str, session_id: &str) -> Result<bool> {
        Fake.conversation_deleted(provider, session_id)
    }
    fn reusable(
        &self,
        schedule: &Schedule,
        session_id: &str,
        hint: Option<&Path>,
    ) -> Result<Option<PathBuf>> {
        Fake.reusable(schedule, session_id, hint)
    }
    fn dispatch(&self, socket: &Path, schedule: &Schedule) -> Result<serde_json::Value> {
        Fake.dispatch(socket, schedule)
    }
    fn resolve_socket(&self, socket: Option<PathBuf>) -> Result<PathBuf> {
        Fake.resolve_socket(socket)
    }
    fn config_path(&self) -> Option<PathBuf> {
        None
    }
    fn keep_finished(&self) -> Result<usize> {
        Ok(20)
    }
    fn coordinated(&self) -> Option<String> {
        Some("a".into())
    }
    fn commit(&self, changes: &[Change]) -> Result<Committed> {
        ensure!(self.reachable.get(), "coordinator_unreachable: down");
        self.committed.borrow_mut().extend(changes.iter().cloned());
        Ok(Committed {
            version: 10,
            records: changes
                .iter()
                .filter_map(|change| change.after.clone())
                .map(|record| Record {
                    target: on("a", 1),
                    ..record
                })
                .collect(),
        })
    }
    fn claim(&self, record: &Record) -> Claimed {
        if !self.reachable.get() {
            return Claimed::Offline;
        }
        if self.stale.get() {
            return Claimed::Stale("lease_stale: elsewhere".into());
        }
        self.claimed.borrow_mut().push(record.clone());
        Claimed::Recorded { version: 20 }
    }
}

fn targeted(paths: &Paths, target: Option<Target>) {
    let mut state = paths.state().unwrap();
    state.records[0].target = target;
    state.coordinator = Some("a".into());
    paths.save("state.json", &state).unwrap();
}

fn run(agents: &Coordinated, paths: &Paths, minute: i64) -> Vec<serde_json::Value> {
    super::super::execute_with(agents, paths, None, None, minute * 60, None, true, |_| {
        Ok(serde_json::json!({}))
    })
    .unwrap()
}

#[test]
fn only_the_target_fires_and_the_coordinator_hears_each_claim() {
    let (_root, paths) = setup();
    let agents = Coordinated::new();
    // Another worker's schedule never fires here; one run nowhere neither.
    targeted(&paths, on("b", 1));
    assert!(run(&agents, &paths, 101).is_empty());
    targeted(&paths, None);
    assert!(run(&agents, &paths, 102).is_empty());
    let elsewhere = super::super::execute_with(
        &agents,
        &paths,
        Some("test"),
        None,
        102 * 60,
        None,
        true,
        |_| panic!("ran on a worker that is not the target"),
    )
    .unwrap();
    assert_eq!(elsewhere[0]["status"], "elsewhere");
    // Its target fires it, and tells the claim and then the outcome.
    targeted(&paths, on("a", 3));
    let ran = run(&agents, &paths, 103);
    assert_eq!(ran[0]["status"], "succeeded");
    let claims = agents.claimed.borrow();
    assert_eq!(claims.len(), 2);
    assert_eq!(claims[0].last_claimed_minute, Some(103));
    assert_eq!(claims[0].target, on("a", 3));
    assert!(claims[1].last_outcome.as_ref().unwrap().finished);
    // Heard at 20, past what the cache took with others' changes between:
    // the coordinator's word at 20 brings those.
    let state = paths.state().unwrap();
    assert_eq!((state.version, state.heard.get("test")), (0, Some(&20)));
}

#[test]
fn a_claim_heard_past_others_changes_takes_them_and_an_older_word_keeps_it() {
    let (_root, paths) = setup();
    let agents = Coordinated::new();
    targeted(&paths, on("a", 1));
    let mut theirs = paths.state().unwrap().records[0].clone();
    theirs.schedule.id = "theirs".into();
    theirs.target = on("b", 1);
    let mut state = paths.state().unwrap();
    state.records.push(theirs.clone());
    state.version = 18;
    paths.save("state.json", &state).unwrap();
    // This worker's claim is heard at 20: b's outcome came at 19.
    assert_eq!(run(&agents, &paths, 103)[0]["status"], "succeeded");
    let ours = paths.state().unwrap().records[0].clone();
    assert_eq!(ours.last_claimed_minute, Some(103));
    // A word from before the claim keeps it.
    let mut before = ours.clone();
    before.last_claimed_minute = None;
    before.last_outcome = None;
    assert!(cache_at(&agents, &paths, 19, vec![before, theirs.clone()]).is_ok());
    let state = paths.state().unwrap();
    assert_eq!(state.records[0].last_claimed_minute, Some(103));
    assert_eq!(state.version, 19);
    // The word at 20 has both: b's outcome is taken, not skipped.
    let mut done = theirs;
    done.last_claimed_minute = Some(7);
    assert!(cache_at(&agents, &paths, 20, vec![ours, done]).unwrap());
    let state = paths.state().unwrap();
    assert_eq!(state.records[1].last_claimed_minute, Some(7));
    assert_eq!(state.version, 20);
    assert!(state.heard.is_empty());
}

#[test]
fn a_stale_claim_never_runs_and_an_offline_one_runs_and_is_told_on_relink() {
    let (_root, paths) = setup();
    let agents = Coordinated::new();
    targeted(&paths, on("a", 1));
    agents.stale.set(true);
    let outcome =
        super::super::execute_with(&agents, &paths, None, None, 101 * 60, None, true, |_| {
            panic!("a stale claim ran")
        })
        .unwrap();
    assert_eq!(outcome[0]["status"], "stale");
    let state = paths.state().unwrap();
    assert_eq!(state.records[0].last_claimed_minute, None);
    assert!(state.history.is_empty());
    // Down: the target runs from its cache and keeps the claim.
    agents.stale.set(false);
    agents.reachable.set(false);
    assert_eq!(run(&agents, &paths, 102)[0]["status"], "succeeded");
    assert_eq!(paths.state().unwrap().unsynced, vec!["test".to_owned()]);
    // An older word from the coordinator leaves the run as it was ...
    let mut old = paths.state().unwrap().records[0].clone();
    old.last_claimed_minute = None;
    old.last_outcome = None;
    assert!(!cache_at(&agents, &paths, 5, vec![old.clone()]).unwrap());
    let state = paths.state().unwrap();
    assert_eq!(state.records[0].last_claimed_minute, Some(102));
    // ... and so does a newer one that has not heard the claim.
    old.schedule.prompt = "changed elsewhere".into();
    cache_at(&agents, &paths, 6, vec![old]).unwrap();
    let state = paths.state().unwrap();
    assert_eq!(state.records[0].schedule.prompt, "changed elsewhere");
    assert_eq!(state.records[0].last_claimed_minute, Some(102));
    assert!(cache_at(&agents, &paths, 6, vec![]).is_ok_and(|changed| !changed));
    // Relinked, it is told once.
    agents.reachable.set(true);
    sync_claims_at(&agents, &paths).unwrap();
    assert_eq!(agents.claimed.borrow().len(), 1);
    assert_eq!(agents.claimed.borrow()[0].last_claimed_minute, Some(102));
    assert!(paths.state().unwrap().unsynced.is_empty());
}

#[test]
fn changes_go_to_the_coordinator_first_and_none_while_it_is_down() {
    let (_root, paths) = setup();
    let agents = Coordinated::new();
    targeted(&paths, on("a", 1));
    let socket = PathBuf::from("/tmp/x.sock");
    request_at(
        &agents,
        &paths,
        &socket,
        Command::Disable { id: "test".into() },
        None,
    )
    .unwrap();
    {
        let committed = agents.committed.borrow();
        assert_eq!(committed.len(), 1);
        assert!(committed[0].before.as_ref().unwrap().schedule.enabled);
        assert!(!committed[0].after.as_ref().unwrap().schedule.enabled);
    }
    // Heard at 10, past the cache's 0: the coordinator's word brings it.
    assert_eq!(paths.state().unwrap().version, 0);
    agents.reachable.set(false);
    let refused = request_at(
        &agents,
        &paths,
        &socket,
        Command::Remove { id: "test".into() },
        None,
    )
    .unwrap_err();
    assert!(
        format!("{refused:#}").contains("coordinator_unreachable"),
        "{refused:#}"
    );
    assert_eq!(paths.state().unwrap().records.len(), 1);
}

#[test]
fn joining_records_this_workers_own_schedules_and_leaving_keeps_those_it_ran() {
    let (_root, paths) = setup();
    let agents = Coordinated::new();
    let mut theirs = paths.state().unwrap().records[0].clone();
    theirs.schedule.id = "theirs".into();
    theirs.target = on("b", 1);
    assert!(cache_at(&agents, &paths, 3, vec![theirs]).unwrap());
    let state = paths.state().unwrap();
    assert_eq!(agents.committed.borrow()[0].id, "test");
    assert!(agents.committed.borrow()[0].before.is_none());
    let ids: Vec<_> = state
        .records
        .iter()
        .map(|r| r.schedule.id.as_str())
        .collect();
    assert_eq!(ids, ["theirs", "test"]);
    assert_eq!(state.records[1].target, on("a", 1));
    assert_eq!(
        (state.coordinator.as_deref(), state.version),
        (Some("a"), 10)
    );
    // Left, it keeps what it ran, as its own.
    left_at(&paths, "a").unwrap();
    let state = paths.state().unwrap();
    let ids: Vec<_> = state
        .records
        .iter()
        .map(|r| r.schedule.id.as_str())
        .collect();
    assert_eq!(ids, ["test"]);
    assert!(state.records[0].target.is_none() && state.coordinator.is_none());
}

#[test]
fn an_older_word_arriving_after_a_commit_keeps_the_edit() {
    let (_root, paths) = setup();
    let agents = Coordinated::new();
    targeted(&paths, on("a", 1));
    let mut state = paths.state().unwrap();
    state.version = 7;
    paths.save("state.json", &state).unwrap();
    let before = state.records.clone();
    let old = before[0].clone();
    state.records[0].schedule.prompt = "edited".into();
    // Committed at 10; another worker's change took 8 and 9.
    super::super::store(&agents, &paths, &before, &mut state).unwrap();
    let state = paths.state().unwrap();
    assert_eq!((state.version, state.heard.get("test")), (7, Some(&10)));
    // The coordinator's word at 8 comes after: the edit stays.
    cache_at(&agents, &paths, 8, vec![old]).unwrap();
    let state = paths.state().unwrap();
    assert_eq!(state.records[0].schedule.prompt, "edited");
    assert_eq!(state.version, 8);
}

#[test]
fn an_older_word_arriving_after_a_commit_keeps_an_add_and_a_delete() {
    let (_root, paths) = setup();
    let agents = Coordinated::new();
    targeted(&paths, on("a", 1));
    let mut state = paths.state().unwrap();
    state.version = 7;
    paths.save("state.json", &state).unwrap();
    let old = state.records[0].clone();
    // Delete the one schedule and add another, committed at 10.
    let before = state.records.clone();
    let mut added = old.clone();
    added.schedule.id = "added".into();
    state.records = vec![added];
    super::super::store(&agents, &paths, &before, &mut state).unwrap();
    // The coordinator's word at 8, from before either, comes after.
    cache_at(&agents, &paths, 8, vec![old]).unwrap();
    let state = paths.state().unwrap();
    let ids: Vec<&str> = state
        .records
        .iter()
        .map(|record| record.schedule.id.as_str())
        .collect();
    assert_eq!(ids, ["added"]);
    // The word at 10 brings both; nothing is left heard.
    let mut kept = state.records[0].clone();
    kept.target = on("a", 1);
    cache_at(&agents, &paths, 10, vec![kept]).unwrap();
    let state = paths.state().unwrap();
    assert_eq!(state.records.len(), 1);
    assert!(state.heard.is_empty());
}
