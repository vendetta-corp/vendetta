//! The router's tests, one module per stage, over the shared harness.

use super::*;
use parking_lot::Mutex;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;

use super::harness::{
    FakeTranscriber, FakeTransport, Harness, Scripted, agent, allow_progress_edit, batch, button,
    click, commentary, configure_master, delete_click, destination, document_paths, enable_hub,
    final_reference, fixture, historical_update, hub_snapshot, image_bytes, local_request,
    make_master, master_fixture, master_launch_count, mutations, native_answers, open,
    pending_question, platform_fixture, prepare_dead_resume, project_agent, queue_voice,
    reference_to, remote_document, reopen, replies, resume_calls, resume_elsewhere, retry_button,
    rich_update, sent_text, sent_texts, session_fixture, settle_voice, status_click, tagged_wav,
    tick_voice, todo_plan, update, voice_fixture, without_harness, wizard_click,
};

/// The state a next process would read from `path`: the state file with the
/// small file beside it applied (`cursors.rs`).
fn on_disk(path: &Path) -> Value {
    serde_json::to_value(StateFile::open(path.to_owned()).unwrap().1.unwrap()).unwrap()
}

mod agy_sending;
mod albums;
mod chats_project;
mod commits;
mod cursors;
mod deleting;
mod delivery;
mod delivery_timeouts;
mod expiry;
mod fleet_keys;
mod guards;
mod health;
mod hearing;
mod held_approvals;
mod held_commands;
mod held_passing;
mod held_terminals;
mod hostless;
mod idle;
mod late_exit;
mod left_chats;
mod loading;
mod main_chat;
mod master_start;
mod missed;
mod moving;
mod muted_chats;
mod new_session;
mod not_yet;
mod notices;
mod opened_chats;
mod outcomes;
mod personal;
mod plans;
mod progress;
mod project_groups;
mod providers;
mod question_menus;
mod quoting;
mod remote_media;
mod reply_files;
mod resuming;
mod retirement;
mod sandbox_agents;
mod saved;
mod silent;
mod slash;
mod tick_events;
mod topic_names;
mod unlisted;
mod voice_notes;
mod waiting;
mod wizard;
