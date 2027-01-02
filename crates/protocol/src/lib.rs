//! Shared vocabulary between the Vendetta core and its plugins.

pub mod agent;
pub mod computers;
pub mod config;
pub mod deletion;
mod dictation;
pub mod group_prompt;
mod harness;
pub mod history;
mod keys;
mod master;
mod messages;
pub mod moving;
pub mod overview;
mod page_check;
mod pages;
pub mod pane;
mod photo;
pub mod plan;
pub mod plugin_settings;
pub mod plugin_shared_keys;
pub mod project_file;
pub mod prompt_lines;
mod questions;
pub mod reach;
pub mod reference;
pub mod relayed;
pub mod rpc;
pub mod schedule_run;
pub mod schema;
pub mod secrets;
pub mod services;
mod session;
pub mod shared_keys;
pub mod sharing;
mod shortcuts;
pub mod tasks;
pub mod web;
mod wire;

pub use agent::{
    AgentInfo, AgentWorker, AuthFailed, Declared, FORCE_STOP_AFTER_MS, Placement, RELOAD_PENDING,
    ResumedReadiness, Sandbox, SandboxState, ShareGiven, Shared, SharedState, StaleBuild, State,
    resumed_agent_readiness,
};

/// Marks a provider process Vendetta itself runs for a utility task, such as
/// rewriting a reply for listening. Agent discovery skips such processes and
/// their children.
pub const INTERNAL_ENV: &str = "VENDETTA_INTERNAL";
/// What a gateway upstream's HTTP side tells its session when a server would
/// not start: `params: {server}`, never the cause.
pub const MCP_START_FAILED: &str = "notifications/vendetta/start_failed";
pub use config::{CONFIG_ENV, Icons, PERSON_ENV, TEST_HARNESS_HOME_ENV, test_harness_home};
pub use dictation::Dictation;
pub use harness::{
    Blocker, Capability, DIALOG_CANCEL, DIALOG_ESCAPE, DIALOG_LEAVE, Declaration, Detect, Dialog,
    DialogAnswer, DialogChoice, DialogKey, DialogOption, FieldText, HarnessIcon, HarnessInfo,
    Harnesses, IconRef, LoginProvider, Logo, LogoFormat, LogoRef, MAX_DIALOG_PICKS,
    MAX_DIALOG_TEXT, PaneTitle, ProviderId, Refusals, Runtime, Script, Services, SharedServer,
    TitleStep,
};
pub use keys::{
    conversation_identity, conversation_key, key_provider, logged_identity, logged_key,
    on_its_worker, peer_identity, peer_key, process_identity, process_key, prompt_sandbox,
    prompt_worker, relayed_key, sandbox_identity, sandbox_key, sandbox_name, sandbox_prompt,
    sandbox_target, serialized_key, valid_person_name, valid_sandbox_name, worker_identity,
    worker_key, worker_prompt,
};
pub use master::{Deletion, DeletionState, Destination, Master, MasterStart, TopicRef};
pub use messages::{
    FinalReference, InputBlockReason, MAX_CURSOR_BYTES, MAX_MESSAGE_ID_BYTES,
    MAX_PROGRESS_TEXT_BYTES, MessageImage, Piece, ProgressContent, SOURCE_MARK, THINKING,
    given_source, hash_bytes, marks_at, put_pieces, response_marks, response_of, take_pieces,
    trim_progress,
};
pub use page_check::{MAX_PAGE_BYTES, page_problems};
pub use pages::{
    PageNames, PageOwner, check_new_page_name, fleet_page, page_of, percent_decode, sandbox_page,
    shared_page, splits_once, web_base,
};
pub use photo::{PHOTO_FILE_LEAD, is_media_folder, media_folder, with_photo_file};
pub use questions::{
    Answer, MAX_ANSWER_TEXT, MAX_ID_BYTES, MAX_QUESTION_BYTES, Question, QuestionItem,
    QuestionOption, SizeLimit, valid_nonce,
};
pub use services::{
    At, Caller, CallerKind, MethodDeclaration, PeopleDeclaration, Remote, ServiceCall,
    ServiceDeclaration, valid_service_name,
};
pub use session::{Profile, SessionSettings};
pub use shortcuts::{Action, KEY, MAX_ACTIONS, valid_key, valid_name};
pub use vendetta_app_wire::CHATS;
pub use web::WebClient;
pub use wire::{
    AgentLifecycle, BuildInfo, Event, Frame, Hello, MAX_FRAME, PROTOCOL, SOCKET_ENV, Subscribe,
    Topic, Welcome, read_frame, read_frame_within, socket_path_in, state_key, write_frame,
    write_raw_response, write_response,
};

/// A product timer: a pace or delay, `real` but in a test, which sets
/// `VENDETTA_TEST_<NAME>_MS` or scales its instance's time ([`scaled`]).
pub fn timer(name: &str, real: std::time::Duration) -> std::time::Duration {
    explicit(name).unwrap_or_else(|| scaled(real))
}

/// The code of an error that passes by itself: a worker just started knows its
/// agents before it answers, and nothing was done yet.
pub const WORKER_STARTING: &str = "worker_starting";

/// The code of a read of the message log that waited too long for its turn: ask again.
pub const LOG_BUSY: &str = "log_busy";

/// Whether `said`, an error, passes by itself, nothing done yet: a sandbox that is not linked
/// now, is being updated, or has every channel in use.
pub fn sandbox_not_ready(said: &str) -> bool {
    let code = said.split(':').next().unwrap_or_default();
    ["sandbox_unreachable", "sandbox_updating", "sandbox_busy"].contains(&code)
}

/// How long after its start a worker may answer [`WORKER_STARTING`].
pub fn starting_limit() -> std::time::Duration {
    deadline("WORKER_STARTING", std::time::Duration::from_secs(10))
}

/// A product deadline or silence: how long something may take before it is
/// given up on. Shortened only by `VENDETTA_TEST_<NAME>_MS`, never by a
/// test's time scale, which work under load does not follow.
pub fn deadline(name: &str, real: std::time::Duration) -> std::time::Duration {
    explicit(name).unwrap_or(real)
}

/// The shortest a scaled pace gets: below it, a loop would spin.
pub const SCALED_FLOOR: std::time::Duration = std::time::Duration::from_millis(20);

/// A pace or delay of the product, in the calling thread's instance's time:
/// `real` but in a test that scaled its instance's time
/// (`vendetta_instance::time_scale`), never below [`SCALED_FLOOR`].
pub fn scaled(real: std::time::Duration) -> std::time::Duration {
    let scale = vendetta_instance::time_scale();
    if scale >= 1.0 {
        return real;
    }
    real.mul_f64(scale.max(0.0)).max(SCALED_FLOOR.min(real))
}

fn explicit(name: &str) -> Option<std::time::Duration> {
    millis(&vendetta_instance::var(format!("VENDETTA_TEST_{name}_MS")).ok()?)
}

fn millis(text: &str) -> Option<std::time::Duration> {
    text.parse::<u64>()
        .ok()
        .map(std::time::Duration::from_millis)
}

/// Text a prompt may carry: not blank, at most `limit` bytes, and no
/// control characters but newlines and tabs.
pub fn text_ok(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit && plain(text)
}

/// No control characters but newlines and tabs.
pub fn plain(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
}

/// Set in a sandbox's container: the Vendetta there runs as a sandbox's.
pub const SANDBOX_ENV: &str = "VENDETTA_SANDBOX";

/// Milliseconds since the Unix epoch; 0 before it.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// [`now_ms`] as an `i64`, for fields stored signed.
pub fn now_ms_i64() -> i64 {
    i64::try_from(now_ms()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod timer_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_test_timer_takes_whole_milliseconds_and_ignores_anything_else() {
        let real = Duration::from_secs(20);
        assert_eq!(millis("1500"), Some(Duration::from_millis(1500)));
        assert_eq!(millis("1.5"), None);
        assert_eq!(millis(""), None);
        assert_eq!(timer("UNSET_IN_ANY_TEST", real), real);
        assert_eq!(deadline("UNSET_IN_ANY_TEST", real), real);
        // Unscaled, a pace is real.
        assert_eq!(scaled(real), real);
    }

    #[test]
    fn a_scaled_instance_shortens_paces_to_a_floor_and_never_deadlines() {
        let instance = vendetta_instance::Instance::new("scaled");
        instance.set_time_scale(0.001);
        instance.run(|| {
            assert_eq!(scaled(Duration::from_secs(60)), Duration::from_millis(60));
            assert_eq!(scaled(Duration::from_secs(1)), SCALED_FLOOR);
            assert_eq!(scaled(Duration::from_millis(5)), Duration::from_millis(5));
            assert_eq!(
                timer("UNSET_IN_ANY_TEST", Duration::from_secs(20)),
                Duration::from_millis(20)
            );
            assert_eq!(
                deadline("UNSET_IN_ANY_TEST", Duration::from_secs(20)),
                Duration::from_secs(20)
            );
        });
        assert_eq!(scaled(Duration::from_secs(1)), Duration::from_secs(1));
    }
}
