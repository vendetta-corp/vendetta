//! Runtime, process, and socket utilities for Vendetta's control protocol.

pub mod app_reads;
pub mod bounded;
mod chats;
mod chime;
mod client;
pub mod config;
pub mod deadline;
pub mod deletion;
pub mod dirs;
pub mod idle;
mod kept;
mod kept_log;
#[cfg(target_os = "macos")]
pub mod keychain;
mod lasting;
mod open_files;
pub mod page_state;
pub mod plugin_programs;
pub mod poller;
pub mod process;
pub mod programs;
mod retried;
mod said;
pub mod shared_keys;
mod state;
mod supervised;
mod terminal_tmux;
mod watchdog;

pub use chats::{
    chats_directory, data_directory, in_chats, is_master_directory, master_directory, project,
};
pub use chime::Chime;
pub use client::{
    Answered, Client, Uncertain, WORKER_STOPPED, Waker, may_have_run, nobody_listens, unanswered,
    uncertain, worker,
};
pub use dirs::config_path;
pub use kept::{COORDINATOR_PLUGIN_ENV, Kept, on_coordinator};
pub use kept_log::keep_log;
pub use open_files::raise_open_files;
pub use retried::{RETRIED, ask_once, valid_request_id, with_request_id};
pub use said::{agent_told_by, person_reads, print_error, table};
pub use state::{
    Atomic, StateCache, agent_files, agent_files_prefix, bind_private_socket, keep_state_private,
    launch_lock, load_json, load_state, lock_state_file, notifications_directory, open_state_file,
    private_directory, private_state_directory, read_state, records_directory, runtime_directory,
    socket_path, state_directory, state_directory_of, write_atomic, write_private, write_state,
};
pub use supervised::{
    HANDOVER_ACK_ENV, LAST_ERROR_ENV, QUIET, control_socket, error_line, handover_ack, idle,
    last_error_file, leave_error, rest, run_main, stop_at_once, supervise, take_last_error,
    terminating, terminating_flag, terminating_standby, watch_termination,
};
pub use terminal_tmux::{TERMINAL_TMUX, TerminalTmux, default_tmux_socket};
pub use watchdog::{ARENAS, Heartbeat, WORKER_ARENAS, few_arenas};

/// Programs run within bounds: [`child::OwnedChild`] ends with this process,
/// [`child::LastingChild`] goes on.
pub mod child {
    pub use crate::lasting::LastingChild;
    pub use vendetta_child::*;
}

/// The time since this computer started, its sleep counted: what a grant runs out by. `Instant`
/// stands still while a computer sleeps, and the wall clock jumps. `CLOCK_BOOTTIME` on Linux,
/// `CLOCK_MONOTONIC` elsewhere, which on macOS goes on through sleep.
pub fn boot_now() -> std::time::Duration {
    #[cfg(target_os = "linux")]
    const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
    #[cfg(not(target_os = "linux"))]
    const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: writes one timespec it is given.
    let read = unsafe { libc::clock_gettime(CLOCK, &mut time) };
    assert_eq!(read, 0, "no clock that counts sleep");
    std::time::Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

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

/// A new thing's id, which nobody guesses: 16 lowercase hex digits.
pub fn random_id() -> std::io::Result<String> {
    let mut bytes = [0; 8];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut bytes)?;
    Ok(format!("{:016x}", u64::from_ne_bytes(bytes)))
}

/// Exits on any panic, including one in a background thread, so the supervisor
/// restarts the process instead of leaving it half-dead and reporting healthy.
pub fn exit_on_panic() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        std::process::exit(101);
    }));
}

/// Ends a command quietly once nobody reads what it prints, as in `vendetta agent list |
/// head -1`: `println!` panics there. It exits 141, as one ended by SIGPIPE does: what was
/// left to do is not done. Not for the worker, which outlives its readers.
pub fn quiet_when_unread() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let said = info.payload_as_str().unwrap_or_default();
        if said.starts_with("failed printing to stdout") && said.contains("Broken pipe") {
            std::process::exit(141);
        }
        report(info);
    }));
}
