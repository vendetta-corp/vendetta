//! Deletions: the owner's confirmed deletions, the core's journal, and the auto-delete plan.

use super::*;
use vendetta_protocol::rpc::control::Done;
use vendetta_protocol::rpc::deletions::{
    AutoDeletePlan, BoundChatsDeleted, DeleteBoundChats, DeleteHistory, DeleteSelection, Deletions,
    DeletionsList, DeletionsRecoverPrepared, DeletionsTransition, HistoryDeletionPlan, HistoryPlan,
    PlanHistoryDeletion, PlanSelection, PlannedSelection, Recovered,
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

/// Another worker deleted these conversations of its own (`{keys}`, wrapped):
/// this worker's plugins' chats of them go as an exited conversation's, the
/// coordinator's app's among them. Only the coordinator's link asks.
fn delete_bound_chats(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    ensure!(
        control.is_coordinator_link(),
        "{name} is the coordinator's link's"
    );
    let DeleteBoundChats { keys } = serde_json::from_value(arguments)?;
    ensure!(keys.len() <= 256, "At most 256 conversations");
    let topics = each_deleted(&keys, |key| control.delete_orphaned_chats(key));
    Ok(serde_json::to_value(BoundChatsDeleted { topics })?)
}

/// The chats deleted of each other worker's conversation in `keys`: one that
/// fails is logged, and the rest are still deleted.
fn each_deleted(keys: &[String], mut delete: impl FnMut(&str) -> Result<Option<usize>>) -> usize {
    let mut topics = 0;
    for key in keys
        .iter()
        .filter(|key| vendetta_protocol::worker_identity(key).is_some())
    {
        match delete(key) {
            Ok(deleted) => topics += deleted.unwrap_or(0),
            Err(error) => eprintln!("Deleting the chats of {key}: {error:#}"),
        }
    }
    topics
}

fn deletions_list(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_supervised(name)?;
    let _: DeletionsList = serde_json::from_value(arguments)?;
    let listed =
        vendetta_agents::agents::lifecycle::list(&vendetta_agents::agents::lifecycle::directory())?;
    let exited = vendetta_agents::agents::lifecycle::processes_exited(&listed);
    let requests = listed
        .into_iter()
        .zip(exited)
        .map(|(request, process_exited)| vendetta_protocol::Deletion {
            process_exited,
            provider: request.entry.provider,
            id: request.id,
            conversation_key: request.conversation_key,
            process_key: request.process_key,
            topics: request.topics,
            state: request.state,
        })
        .collect();
    Ok(serde_json::to_value(Deletions { requests })?)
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
        .into_iter()
        .find(|request| request.id == args.id)
        .context("Unknown deletion request")?;
    Ok(serde_json::to_value(Recovered {
        recovered: vendetta_agents::agents::lifecycle::recover_prepared(&directory, &request)?,
    })?)
}

/// A deletion the owner confirmed in the chooser: rebuilt from the
/// current state and carried out only if unchanged. The chooser
/// and its ancestors are never closed.
fn delete_selection(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: DeleteSelection<vendetta_agents::agents::deletion::Deletion> =
        serde_json::from_value(arguments)?;
    control.require_kept_deletion(name, &args.plan)?;
    vendetta_agents::agents::deletion::carry_out(&args.plan, &control.terminals, control.caller())?;
    Ok(serde_json::to_value(Done {})?)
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
    control.require_kept_deletion(name, &plan)?;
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
    plan.scoped_members =
        vendetta_agents::agents::deletion::Deletion::scope_members(&args.scopes, &panes);
    plan.scopes = args.scopes;
    control.require_kept_deletion(name, &plan)?;
    let places = plan.places.clone();
    Ok(serde_json::to_value(PlannedSelection { plan, places })?)
}

/// A confirmed history deletion: carried out only while the entry is
/// still exited and its plan, topics and chats included, is unchanged.
fn delete_history(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: DeleteHistory<vendetta_agents::agents::deletion::Deletion> =
        serde_json::from_value(arguments)?;
    ensure!(
        args.plan.only_one_conversation(),
        "A history deletion deletes one exited conversation"
    );
    let entry = control.exited_history(&args.plan.entries[0].0)?;
    let fresh = vendetta_agents::agents::deletion::exited(&control.terminals.server_key()?, entry)?;
    ensure!(
        serde_json::to_value(&fresh)? == serde_json::to_value(&args.plan)?,
        "This conversation or its chats changed; review the deletion again"
    );
    control.require_kept_deletion(name, &fresh)?;
    vendetta_agents::agents::deletion::carry_out(&fresh, &control.terminals, control.caller())?;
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
    #[test]
    fn a_key_whose_chats_fail_to_delete_leaves_the_rest_deleted() {
        let conversation =
            |session: &str| vendetta_protocol::conversation_key("boot", "claude", 1, "1", session);
        let theirs = |session: &str| {
            vendetta_protocol::worker_key("00112233aabbccdd", &conversation(session)).unwrap()
        };
        let keys = [theirs("a"), conversation("own"), theirs("b"), theirs("c")];
        let mut asked = Vec::new();
        let topics = super::each_deleted(&keys, |key| {
            asked.push(key.to_owned());
            if key == theirs("b") {
                anyhow::bail!("journal unreadable");
            }
            Ok((key == theirs("a")).then_some(2))
        });
        assert_eq!(topics, 2);
        assert_eq!(asked, [theirs("a"), theirs("b"), theirs("c")]);
    }
}
