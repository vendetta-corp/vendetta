//! Deletions: the owner's confirmed deletions, the core's journal, and the auto-delete plan.

use super::deletion_ops::Told;
use super::*;
use vendetta_agents::agents::deletion::{self, Deleting};
use vendetta_protocol::rpc::control::Done;
use vendetta_protocol::rpc::deletions::{
    AutoDeletePlan, BoundChatsDeleted, DeleteBoundChats, DeleteHistory, DeleteSelection,
    DeletedConversation, Deletions, DeletionsList, DeletionsRecoverPrepared, DeletionsTransition,
    HistoryDeletionPlan, HistoryPlan, PlanHistoryDeletion, PlanSelection, PlannedSelection,
    Recovered, SelectionDeleted,
};

pub(super) const METHODS: &[Method] = &[
    ("deletions_list", deletions_list),
    ("deletions_transition", deletions_transition),
    ("deletions_recover_prepared", deletions_recover_prepared),
    ("delete_selection", delete_selection),
    ("plan_history_deletion", plan_history_deletion),
    ("plan_selection", plan_selection),
    ("delete_history", delete_history),
    ("auto_delete_plan", auto_delete_plan),
    ("delete_bound_chats", delete_bound_chats),
];

/// How long one `delete_bound_chats` goes on to a next conversation: a slow
/// plugin takes seconds for each, and the coordinator waits a minute.
const BOUND_CHATS_TIME: Duration = Duration::from_secs(20);

/// Workers of the fleet deleted these conversations of their own: this
/// worker's plugins' chats of them go as an exited conversation's, the
/// coordinator's app's among them. Only the coordinator's link asks, again
/// until its app is connected and none is left.
fn delete_bound_chats(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    ensure!(
        control.is_coordinator_link(),
        "{name} is the coordinator's link's"
    );
    let DeleteBoundChats { deleted, app } = serde_json::from_value(arguments)?;
    ensure!(deleted.len() <= 256, "At most 256 conversations");
    ensure!(
        !app || vendetta_agents::agents::lifecycle::binds_chats(&crate::worker::relay::name(
            vendetta_plugins::APP
        )),
        "the coordinator's app is not connected"
    );
    // One that runs again may not be listed yet.
    crate::control::server::ensure_listed()?;
    let me = vendetta_base::enrollment::worker_id();
    let own = crate::worker::fleet::running(&control.call_local("list_agents", json!({}))?);
    let others = crate::worker::fleet::others_running();
    let until = Instant::now() + BOUND_CHATS_TIME;
    let answer = each_deleted(&deleted, until, |worker, key, processes| {
        // Its own chats are bound by the plain key, as its own Delete asks.
        let mine = me.as_deref() == Some(worker);
        let listed = if mine {
            Some(own.as_slice())
        } else {
            others.of(worker)
        };
        match fate(key, processes, listed) {
            Fate::Resumed => Ok(Some(0)),
            Fate::Unsure => Ok(None),
            Fate::Gone if mine => Ok(Some(
                control
                    .delete_orphaned_chats(key, Told::Already, false)?
                    .unwrap_or(0),
            )),
            Fate::Gone => {
                let wrapped = vendetta_protocol::worker_key(worker, key).context("Invalid key")?;
                let topics = control.delete_orphaned_chats(&wrapped, Told::Already, false)?;
                Ok(Some(topics.unwrap_or(0)))
            }
        }
    });
    Ok(serde_json::to_value(answer)?)
}

/// What a deleted conversation is by now, as its worker lists its agents.
#[derive(Debug, PartialEq, Eq)]
enum Fate {
    Gone,
    /// It runs again, in a process its deletion never knew: its chats and marks
    /// are the new run's.
    Resumed,
    /// Its worker does not answer, or lists the deleted process still.
    Unsure,
}

fn fate(key: &str, processes: &[String], listed: Option<&[(String, String)]>) -> Fate {
    let Some(listed) = listed else {
        return Fate::Unsure;
    };
    let mut runs = listed
        .iter()
        .filter(|(conversation, _)| conversation == key)
        .map(|(_, process)| process)
        .peekable();
    if runs.peek().is_none() {
        Fate::Gone
    } else if runs.any(|process| !processes.contains(process)) {
        Fate::Resumed
    } else {
        Fate::Unsure
    }
}

/// The chats deleted of each conversation in `deleted`, given to `delete` as its
/// worker, its key there, and its processes: one that fails, one it answers
/// `None` for, and those not reached by `until` are left; the rest are still
/// deleted. Each reason is logged once.
fn each_deleted(
    deleted: &[DeletedConversation],
    until: Instant,
    mut delete: impl FnMut(&str, &str, &[String]) -> Result<Option<usize>>,
) -> BoundChatsDeleted {
    let mut all = BoundChatsDeleted::default();
    let mut reasons = std::collections::BTreeSet::new();
    for one in deleted {
        let Some((worker, key)) = vendetta_protocol::worker_identity(&one.conversation) else {
            continue;
        };
        let topics = if Instant::now() < until {
            delete(worker, key, &one.processes).unwrap_or_else(|error| {
                reasons.insert(format!("{error:#}"));
                None
            })
        } else {
            None
        };
        match topics {
            Some(topics) => all.topics += topics,
            None => all.left.push(one.conversation.clone()),
        }
    }
    for reason in reasons {
        eprintln!("Chats of conversations deleted in the fleet wait: {reason}");
    }
    all
}

fn deletions_list(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_supervised(name)?;
    let args: DeletionsList = serde_json::from_value(arguments)?;
    let directory = vendetta_agents::agents::lifecycle::directory();
    let (stamp, listed) = vendetta_agents::agents::lifecycle::list_stamped(&directory)?;
    let exited = vendetta_agents::agents::lifecycle::processes_exited(&listed);
    type CachedDeletions = (
        PathBuf,
        Option<vendetta_agents::agents::lifecycle::FolderStamp>,
        Vec<bool>,
        u64,
        Arc<str>,
    );
    vendetta_instance::instance_local! {
        static LAST: std::sync::Mutex<Option<CachedDeletions>> = std::sync::Mutex::new(None);
    }
    vendetta_instance::instance_local! {
        static GEN: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(initial_generation());
    }
    let cacheable = stamp.is_some() || !directory.join("lifecycle").exists();
    if cacheable
        && let Some((cached_dir, cached_stamp, cached_exited, generation, raw)) = LAST
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        && *cached_dir == directory
        && *cached_stamp == stamp
        && *cached_exited == exited
    {
        if args.since == Some(*generation) {
            return Ok(json!({"generation": generation, "unchanged": true}));
        }
        return Ok(control.set_raw_reply(Arc::clone(raw)));
    }
    let generation = GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let requests = listed
        .iter()
        .zip(exited.iter().copied())
        // One that ran again since is no deleted one: its chat and changes stay.
        .filter(|(request, _)| !request.ran_again)
        .map(|(request, process_exited)| vendetta_protocol::Deletion {
            process_exited,
            provider: request.entry.provider.clone(),
            id: request.id.clone(),
            conversation_key: request.conversation_key.clone(),
            process_key: request.process_key.clone(),
            topics: request.topics.clone(),
            state: request.state,
        })
        .collect();
    let raw: Arc<str> = serde_json::to_string(&Deletions {
        requests,
        generation: Some(generation),
        unchanged: false,
    })?
    .into();
    if cacheable {
        *LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((directory, stamp, exited, generation, Arc::clone(&raw)));
    }
    Ok(control.set_raw_reply(raw))
}

/// Seeds `GEN` uniquely per worker instance so a plugin that stayed running
/// across a worker restart never collides with the new worker's first generation.
fn initial_generation() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let pid = std::process::id() as u64;
    (((nanos ^ pid.rotate_left(17)) & 0xFFFF_FFFF) << 20).max(1 << 20) | 1
}

fn deletions_transition(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_supervised(name)?;
    let args: DeletionsTransition = serde_json::from_value(arguments)?;
    vendetta_agents::agents::lifecycle::transition(
        &vendetta_agents::agents::lifecycle::directory(),
        &args.id,
        args.expected,
        args.next,
    )?;
    Ok(serde_json::to_value(Done {})?)
}

/// The request is looked up by ID in the core's own journal, never
/// taken from the caller.
fn deletions_recover_prepared(
    control: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    control.require_supervised(name)?;
    let args: DeletionsRecoverPrepared = serde_json::from_value(arguments)?;
    let directory = vendetta_agents::agents::lifecycle::directory();
    let request = vendetta_agents::agents::lifecycle::list(&directory)?
        .iter()
        .find(|request| request.id == args.id)
        .cloned()
        .context("Unknown deletion request")?;
    Ok(serde_json::to_value(Recovered {
        recovered: vendetta_agents::agents::lifecycle::recover_prepared(&directory, &request)?,
    })?)
}

/// A deletion the owner confirmed in the chooser: rebuilt from the
/// current state and carried out only if unchanged. The chooser
/// and its ancestors are never closed. What another Delete took before this
/// one's turn is left out.
fn delete_selection(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    crate::control::server::ensure_listed()?;
    let args: DeleteSelection<vendetta_agents::agents::deletion::Deletion> =
        serde_json::from_value(arguments)?;
    let _turn = Deleting::all_of(&args.plan)?;
    let Some(plan) = deletion::left_of(args.plan, &control.terminals)? else {
        return Ok(serde_json::to_value(SelectionDeleted::default())?);
    };
    control.require_kept_deletion(name, &plan, false)?;
    let continues = vendetta_agents::agents::deletion::carry_out(
        &plan,
        &control.terminals,
        control.caller(),
        !control.decides_for_owner(),
    )?;
    Ok(serde_json::to_value(SelectionDeleted { continues })?)
}

/// What deleting one exited history entry deletes, for the owner to
/// confirm: the conversation and every topic and chat bound to it.
fn plan_history_deletion(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: PlanHistoryDeletion = serde_json::from_value(arguments)?;
    let listed = control
        .archives
        .get(&args.id)
        .context("Unknown history handle; call list_history first")?
        .clone();
    let entry = control.exited_history(&listed)?;
    let plan =
        vendetta_agents::agents::deletion::exited(&control.terminals.server_key()?, entry.clone())?;
    control.require_kept_deletion(name, &plan, args.unless_kept)?;
    let topics = plan.entries[0]
        .1
        .iter()
        .filter_map(|topic| plan.place(topic))
        .cloned()
        .collect();
    let title = if vendetta_agents::agents::master_start::is_master(
        control.master_project(),
        &entry.project,
        &entry.cwd,
    ) {
        MASTER.into()
    } else {
        entry.title.clone()
    };
    Ok(serde_json::to_value(HistoryDeletionPlan {
        conversation_key: vendetta_agents::agents::lifecycle::conversation(&entry),
        plan: HistoryPlan::Here(plan),
        title,
        provider: entry.provider,
        project: entry.project,
        topics,
    })?)
}

/// The plan for what the owner selected, for them to confirm: built from
/// the worker's own state as `delete_selection` rebuilds it, so the plan
/// lives in one place.
fn plan_selection(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: PlanSelection = serde_json::from_value(arguments)?;
    let mut panes = control.terminals.panes()?;
    vendetta_agents::agents::discovery::Monitor::default().refresh(&mut panes);
    let mut plan = vendetta_agents::agents::deletion::planned(
        &control.terminals.server_key()?,
        args.targets,
        &panes,
        args.entries,
    )?;
    plan.scoped_members = vendetta_protocol_rt::deletion::scope_members(&args.scopes, &panes);
    plan.scopes = args.scopes;
    control.require_kept_deletion(name, &plan, false)?;
    let places = plan.places.clone();
    Ok(serde_json::to_value(PlannedSelection { plan, places })?)
}

/// A confirmed history deletion: carried out only while the entry is
/// still exited and its plan, topics and chats included, is unchanged. One
/// that another Delete took before this one's turn is gone, as asked.
fn delete_history(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: DeleteHistory<vendetta_agents::agents::deletion::Deletion> =
        serde_json::from_value(arguments)?;
    ensure!(
        args.plan.only_one_conversation(),
        "A history deletion deletes one exited conversation"
    );
    let listed = &args.plan.entries[0].0;
    let conversation = vendetta_agents::agents::lifecycle::conversation(listed);
    let _turn = Deleting::begin(&conversation)?;
    let entry = match control.exited_history(listed) {
        Err(_) if deletion::gone(&conversation).unwrap_or(false) => {
            return Ok(serde_json::to_value(
                vendetta_protocol::rpc::deletions::HistoryDeleted {},
            )?);
        }
        entry => entry?,
    };
    let fresh = vendetta_agents::agents::deletion::exited(&control.terminals.server_key()?, entry)?;
    ensure!(
        serde_json::to_value(&fresh)? == serde_json::to_value(&args.plan)?,
        "This conversation or its chats changed; review the deletion again"
    );
    control.require_kept_deletion(name, &fresh, args.unless_kept)?;
    vendetta_agents::agents::deletion::carry_out(
        &fresh,
        &control.terminals,
        control.caller(),
        args.unless_kept || !control.decides_for_owner(),
    )?;
    Ok(serde_json::to_value(
        vendetta_protocol::rpc::deletions::HistoryDeleted {},
    )?)
}

/// What the next auto-delete pass would delete, and why the rest
/// stay; deletes nothing.
fn auto_delete_plan(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: AutoDeletePlan = serde_json::from_value(arguments)?;
    let (entries, master, _) = control.auto_delete_view()?;
    let plan = vendetta_agents::agents::auto_delete::plan(
        &entries,
        master,
        chrono::Utc::now().timestamp_millis(),
    );
    Ok(serde_json::to_value(plan)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEIRS: &str = "00112233aabbccdd";

    fn conversation(session: &str) -> String {
        vendetta_protocol::conversation_key("boot", "claude", 1, "1", session)
    }

    fn deleted(session: &str) -> DeletedConversation {
        DeletedConversation {
            conversation: vendetta_protocol::worker_key(THEIRS, &conversation(session)).unwrap(),
            processes: vec!["p".into()],
        }
    }

    #[test]
    fn a_key_whose_chats_fail_to_delete_leaves_the_rest_deleted() {
        let plain = DeletedConversation {
            conversation: conversation("own"),
            ..Default::default()
        };
        let told = [
            deleted("a"),
            plain,
            deleted("b"),
            deleted("c"),
            deleted("d"),
        ];
        let mut asked = Vec::new();
        let later = Instant::now() + Duration::from_secs(600);
        let answer = each_deleted(&told, later, |worker, key, processes| {
            assert_eq!((worker, processes), (THEIRS, &["p".to_owned()][..]));
            asked.push(key.to_owned());
            if key == conversation("b") {
                bail!("journal unreadable");
            }
            Ok((key != conversation("c")).then_some(2))
        });
        assert_eq!(answer.topics, 4);
        let left = [deleted("b"), deleted("c")].map(|one| one.conversation);
        assert_eq!(answer.left, left, "they alone are asked again");
        assert_eq!(asked, ["a", "b", "c", "d"].map(conversation));
    }

    #[test]
    fn a_slow_plugins_conversations_past_the_time_are_left() {
        let told = [deleted("a"), deleted("b")];
        let answer = each_deleted(&told, Instant::now(), |_, _, _| panic!("asked"));
        assert_eq!(answer.left.len(), 2);
    }

    #[test]
    fn a_conversation_deleted_is_gone_resumed_or_not_known_yet() {
        let listed = |process: &str| vec![("c".to_owned(), process.to_owned())];
        let of = |listed: Option<&[(String, String)]>| fate("c", &["old".into()], listed);
        assert_eq!(of(Some(&[])), Fate::Gone);
        assert_eq!(of(Some(&[("x".into(), "old".into())])), Fate::Gone);
        // Running again: its chat and marks are the new run's.
        assert_eq!(of(Some(&listed("new"))), Fate::Resumed);
        // A listing from before the deletion, and a worker that says nothing.
        assert_eq!(of(Some(&listed("old"))), Fate::Unsure);
        assert_eq!(of(None), Fate::Unsure);
    }
}
