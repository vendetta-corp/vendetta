//! Which calls and lines a worker may send on its link, and which of them a
//! contained worker may: one on a host another worker made (docs/dev/hosts.md). A
//! contained worker reaches no other worker, but to tell a manager of its own
//! agents what they did, and changes nothing they share.
//! [`CALLS`] names every call, and [`admit`] is asked before any is served,
//! so one that is not named is served to nobody.

use super::{Own, serve::Coordinator};
use anyhow::{Context, Result, ensure};
use vendetta_protocol::Event;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum For {
    /// Every worker: what it answers a contained one is its own alone.
    Every,
    /// The owner's own workers.
    Owners,
}

pub const CALLS: &[(&str, For)] = &[
    ("coordinator_app", For::Every),
    // Answered the holder: a contained worker is granted none.
    ("leases_sync", For::Every),
    // Refused, for a worker too old to ask for jobs.
    ("lease_acquire", For::Every),
    // Its own conversations, wrapped as its.
    ("fleet_chats_deleted", For::Every),
    // [`TO_OTHERS`] alone.
    ("fleet_call", For::Every),
    // Answered that no other worker is there, as to a worker alone.
    ("fleet_list", For::Every),
    // Itself alone.
    ("list_workers", For::Every),
    // Its places alone (`projects.rs`).
    ("projects_sync", For::Every),
    // A run of a schedule that targets it.
    ("schedules_claim", For::Every),
    // Its own agents alone (`Shared::beyond`).
    ("shared_merge", For::Every),
    ("shared_set", For::Every),
    ("coordinator_cancel_invite", For::Owners),
    ("coordinator_invite_for", For::Owners),
    ("coordinator_local_secret", For::Owners),
    ("coordinator_provisioned", For::Owners),
    ("coordinator_remove_provisioned", For::Owners),
    ("credential_forget", For::Owners),
    ("credential_get", For::Owners),
    ("credential_list", For::Owners),
    ("credential_put", For::Owners),
    ("credential_recipients", For::Owners),
    ("fleet_delete_later", For::Owners),
    ("fleet_take_back_deletion", For::Owners),
    // The owner's computers, which a contained worker is told nothing of.
    ("fleet_pick_place", For::Owners),
    // Answered the computer that holds the proxy's grant alone (`proxies.rs`).
    ("fleet_proxy", For::Owners),
    ("home_about", For::Owners),
    ("home_move", For::Owners),
    ("home_ready", For::Owners),
    ("home_settle", For::Owners),
    ("home_stands", For::Owners),
    ("home_trouble", For::Owners),
    ("home_waiting", For::Owners),
    // Group chats, as their app asks for them there, and reads what was said (`groups.rs`).
    ("group_add", For::Owners),
    ("group_add_person", For::Owners),
    ("group_ask_again", For::Owners),
    ("group_attach", For::Owners),
    ("group_bring", For::Owners),
    ("group_cancel_ask", For::Owners),
    ("group_create", For::Owners),
    ("group_delete", For::Owners),
    ("group_for_person", For::Owners),
    ("group_hand_over", For::Owners),
    ("group_interrupt", For::Owners),
    ("group_list", For::Owners),
    ("group_log", For::Owners),
    ("group_mute", For::Owners),
    ("group_people", For::Owners),
    ("group_remove", For::Owners),
    ("group_rename", For::Owners),
    ("group_send", For::Owners),
    ("lease_fence", For::Owners),
    ("lease_release", For::Owners),
    ("lease_renew", For::Owners),
    // Its own message log's copy, which it alone writes (`message_logs.rs`).
    ("log_anew", For::Owners),
    ("log_at", For::Owners),
    ("log_copy", For::Owners),
    ("log_copy_of", For::Owners),
    ("log_copy_part", For::Owners),
    ("log_copy_pieces", For::Owners),
    ("log_delete", For::Owners),
    ("log_file", For::Owners),
    ("log_session_at", For::Owners),
    ("log_session_keep", For::Owners),
    ("log_session_looked", For::Owners),
    ("log_session_pieces", For::Owners),
    ("log_session_put", For::Owners),
    ("log_sums", For::Owners),
    ("plugin_install_confirm", For::Owners),
    ("plugin_install_retry", For::Owners),
    ("plugin_installs", For::Owners),
    // The owner's computers by name.
    ("plugin_runs", For::Owners),
    ("plugin_state_get", For::Owners),
    ("plugin_state_put", For::Owners),
    ("projects_bindings", For::Owners),
    ("projects_set", For::Owners),
    ("projects_trust", For::Owners),
    ("projects_workflows", For::Owners),
    ("schedules_commit", For::Owners),
    ("worker_set_icon", For::Owners),
];

/// The one method a contained worker asks of another by `fleet_call`: a team
/// update to a manager of its own agents (`Router::team_update`). Any other is
/// refused, so what `vendetta_protocol::reach` lets the owner's workers ask of
/// each other, now or later, reaches none from it.
pub const TO_OTHERS: &str = "team_update";

/// Whose line `own` is on a worker's link; none for one no worker sends there.
/// It names every line, so a new one is to be classified here.
pub(super) fn line(own: &Own) -> Option<For> {
    match own {
        // Pipes to its own proxy targets, and for the owner's the library.
        Own::Connect { .. } | Own::ResumePipe { .. } | Own::ResumedPipe { .. } => Some(For::Every),
        // Its own lists, which the owner's workers read.
        Own::Agents(_) | Own::List { .. } => Some(For::Every),
        // The owner's devices and read markers, and what the fleet installs.
        Own::Paired { .. }
        | Own::Reads { .. }
        | Own::PluginsState(_)
        | Own::Harnesses { .. }
        | Own::MasterStart(_)
        | Own::HolderFolders { .. } => Some(For::Owners),
        // A connection's first line, answered before any link.
        Own::Hello(_)
        | Own::Join(_)
        | Own::Leave { .. }
        | Own::Upload { .. }
        | Own::UploadEnd
        | Own::Fetch { .. }
        | Own::UpdateReport { .. } => None,
        // The link's own beat, answered before it comes here.
        Own::Ping | Own::Pong => None,
        // The coordinator's to say.
        Own::Welcome { .. }
        | Own::ProxyFolders { .. }
        | Own::Proxies(_)
        | Own::Joined(_)
        | Own::Left
        | Own::Refused { .. }
        | Own::Leases { .. }
        | Own::Devices { .. }
        | Own::Credentials { .. }
        | Own::Uploaded { .. }
        | Own::Release(_)
        | Own::FetchEnd
        | Own::Noted
        | Own::Update { .. }
        | Own::Rollback { .. }
        | Own::Master(_)
        | Own::Shared { .. }
        | Own::Schedules { .. }
        | Own::SharedSettings { .. }
        | Own::Installs(_)
        | Own::AgentsAgain {}
        | Own::ListAgain { .. } => None,
    }
}

/// Which workers hear another's `event`: of the fleet a contained one hears
/// only that the projects changed, on which it syncs its own places.
pub(super) fn event(event: &Event) -> For {
    match event {
        Event::Projects => For::Every,
        _ => For::Owners,
    }
}

/// Refuses worker `id`'s call of `method` unless [`CALLS`] gives it that; and
/// whether the worker is contained. One no longer enrolled makes none: what it
/// left behind was dropped.
pub(super) fn admit(coordinator: &Coordinator, id: &str, method: &str) -> Result<bool> {
    let (_, whose) = CALLS
        .iter()
        .find(|(name, _)| *name == method)
        .with_context(|| format!("Unknown method {method} on the coordinator's link"))?;
    let contained = !coordinator.registry.is_owner_worker(id);
    ensure!(
        !contained || coordinator.registry.provisioned(id),
        "Worker {id} is not enrolled"
    );
    ensure!(
        !contained || *whose == For::Every,
        "{}: worker {id} runs on a host another worker made, and {method} is only for the owner's own workers",
        vendetta_protocol::rpc::hosts::PROVISIONED_HOST
    );
    Ok(contained)
}
