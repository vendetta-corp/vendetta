//! The router's tests, one module per stage, over the shared harness.

use super::*;
use parking_lot::Mutex;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;

mod harness;
use harness::{
    FakeTranscriber, FakeTransport, Harness, Scripted, agent, allow_progress_edit, app_fixture,
    app_messages, app_topic, batch, button, click, commentary, delete_click, destination,
    document_paths, enable_hub, final_reference, fixture, historical_update, hub_snapshot,
    image_bytes, local_request, master_fixture, master_launch_count, mutations, native_answers,
    open, open_with, pending_question, platform_fixture, prepare_dead_resume, project_agent,
    queue_voice, remote_document, reopen, replies, resume_calls, retry_button, rich_update,
    sent_text, sent_texts, session_fixture, settle_voice, status_click, tagged_wav, tick_voice,
    todo_plan, update, voice_fixture, wizard_click,
};

mod albums;
mod app_transport;
mod deleting;
mod delivery;
mod delivery_timeouts;
mod expiry;
mod guards;
mod hostless;
mod idle;
mod images_out;
mod machine_agents;
mod master_start;
mod muted_chats;
mod new_session;
mod outcomes;
mod personal;
mod progress;
mod project_groups;
mod providers;
mod question_menus;
mod quoting;
mod resuming;
mod retirement;
mod slash;
mod status_cards;
mod tick_events;
mod todos;
mod topic_names;
mod voice_notes;
mod wizard;
