//! Shared vocabulary between the Vendetta core and its plugins.

pub mod agent;
pub mod app_reads;
mod chats;
mod client;
pub mod config;
pub mod deletion;
mod dictation;
pub mod dirs;
mod harness;
pub mod heap;
pub mod history;
mod keys;
mod master;
mod messages;
pub mod overview;
mod page_check;
mod pages;
pub mod pane;
mod photo;
pub mod plan;
pub mod plugin_settings;
pub mod plugin_shared_keys;
pub mod process;
pub mod programs;
pub mod project_file;
mod questions;
pub mod reference;
pub mod relayed;
mod retried;
pub mod rpc;
pub mod schedule_run;
pub mod schema;
pub mod secrets;
pub mod services;
mod session;
pub mod shared_keys;
pub mod sharing;
mod shortcuts;
mod state;
mod supervised;
pub mod tasks;
mod terminal_tmux;
mod watchdog;
mod wire;

pub use agent::{
    AgentInfo, AgentWorker, AuthFailed, Declared, FORCE_STOP_AFTER_MS, Placement, RELOAD_PENDING,
    Sandbox, SandboxState, ShareGiven, Shared, SharedState, StaleBuild, State,
};

/// Marks a provider process Vendetta itself runs for a utility task, such as
/// rewriting a reply for listening. Agent discovery skips such processes and
/// their children.
pub const INTERNAL_ENV: &str = "VENDETTA_INTERNAL";
/// What the admin's proxy tells a target's `vendetta mcp-bridge` when a shared
/// server would not start: `params: {server}`, never the cause.
pub const MCP_START_FAILED: &str = "notifications/vendetta/start_failed";
pub use chats::{
    CHATS, chats_directory, data_directory, in_chats, is_master_directory, master_directory,
};
pub use client::{Client, Uncertain, uncertain};
pub use config::{CONFIG_ENV, Icons, config_path};
pub use dictation::Dictation;
pub use harness::{
    Blocker, Capability, DIALOG_CANCEL, DIALOG_ESCAPE, DIALOG_LEAVE, Declaration, Detect, Dialog,
    DialogAnswer, DialogChoice, DialogKey, DialogOption, HarnessIcon, HarnessInfo, Harnesses,
    IconRef, LoginProvider, Logo, LogoFormat, LogoRef, MAX_DIALOG_TEXT, PaneTitle, ProviderId,
    Refusals, Runtime, Script, Services, TitleStep,
};
pub use keys::{
    conversation_identity, conversation_key, key_provider, peer_identity, peer_key,
    process_identity, process_key, sandbox_identity, sandbox_key, sandbox_name, serialized_key,
    valid_person_name, valid_sandbox_name, worker_identity, worker_key,
};
pub use master::{Deletion, DeletionState, Destination, Master, MasterStart, TopicRef};
pub use messages::{
    FinalReference, InputBlockReason, MAX_CURSOR_BYTES, MAX_MESSAGE_ID_BYTES,
    MAX_PROGRESS_TEXT_BYTES, MessageImage, ProgressContent, THINKING, inside_thinking,
    trim_progress,
};
pub use page_check::{MAX_PAGE_BYTES, page_problems};
pub use pages::{linked_page, page_link, percent_decode, web_base};
pub use photo::{PHOTO_FILE_LEAD, is_media_folder, media_folder, with_photo_file};
pub use questions::{
    Answer, MAX_ANSWER_TEXT, MAX_ID_BYTES, MAX_QUESTION_BYTES, Question, QuestionItem,
    QuestionOption, SizeLimit, valid_nonce,
};
pub use retried::{RETRIED, ask_once, valid_request_id, with_request_id};
pub use services::{
    At, Caller, CallerKind, MethodDeclaration, PeopleDeclaration, Remote, ServiceCall,
    ServiceDeclaration, valid_service_name,
};
pub use session::{Profile, SessionSettings};
pub use shortcuts::{Action, KEY, MAX_ACTIONS, valid_key, valid_name};
pub use state::{
    Atomic, StateCache, bind_private_socket, launch_lock, load_json, load_state, lock_state_file,
    notifications_directory, open_state_file, private_directory, private_state_directory,
    read_state, runtime_directory, state_directory, state_directory_of, write_atomic,
    write_private, write_state,
};
pub use supervised::{control_socket, idle, run_main, supervise, terminating, watch_termination};
pub use terminal_tmux::{TERMINAL_TMUX, TerminalTmux, default_tmux_socket};
pub use watchdog::{Heartbeat, few_arenas};
pub use wire::{
    AgentLifecycle, BuildInfo, Event, Frame, Hello, MAX_FRAME, PROTOCOL, SOCKET_ENV, Subscribe,
    Topic, Welcome, read_frame, read_frame_within, socket_path, socket_path_in, write_frame,
};

/// A monotonic clock of a few milliseconds' resolution that costs no system
/// call: on Linux `CLOCK_MONOTONIC_COARSE`, read from memory the kernel
/// shares, where `Instant::now()` is a system call whenever the sandbox's
/// clock source is not the TSC (an HPET, about a microsecond each). For
/// checks run on every item of a pass, such as a cache entry's age.
pub fn coarse_now() -> std::time::Duration {
    #[cfg(target_os = "linux")]
    {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: writes one timespec it is given.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_COARSE, &mut time) } == 0 {
            return std::time::Duration::new(time.tv_sec as u64, time.tv_nsec as u32);
        }
    }
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed()
}

/// A product timer: a pace or delay, `real` but in a test, which sets
/// `VENDETTA_TEST_<NAME>_MS` or scales its instance's time ([`scaled`]).
pub fn timer(name: &str, real: std::time::Duration) -> std::time::Duration {
    explicit(name).unwrap_or_else(|| scaled(real))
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

/// Exits on any panic, including one in a background thread, so the supervisor
/// restarts the process instead of leaving it half-dead and reporting healthy.
pub fn exit_on_panic() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        std::process::exit(101);
    }));
}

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
