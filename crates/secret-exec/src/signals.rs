//! Signals while a command runs: those another process sends this one go on to the command,
//! so stopping the CLI stops the command and the CLI still cleans up and exits with its
//! status; the terminal's (Ctrl-C) reach the command directly, as it shares the process group.

use libc::{c_int, c_void, siginfo_t};
use std::{
    io, mem, ptr,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicI32, Ordering::SeqCst},
    },
};

const FORWARDED: [c_int; 4] = [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM];

/// One command at a time owns the handlers.
static LOCK: Mutex<()> = Mutex::new(());
/// The command's pid; 0 before it starts, -1 once it has exited.
static CHILD: AtomicI32 = AtomicI32::new(0);
/// A signal not yet forwarded.
static PENDING: AtomicI32 = AtomicI32::new(0);

/// The handlers, installed for one command; dropping restores what was there.
pub(crate) struct Forwarding {
    _lock: MutexGuard<'static, ()>,
    saved: Option<[libc::sigaction; FORWARDED.len()]>,
}

impl Forwarding {
    pub(crate) fn install() -> io::Result<Self> {
        let lock = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        CHILD.store(0, SeqCst);
        PENDING.store(0, SeqCst);
        // SAFETY: sigaction is plain data; all zeroes is a valid empty action.
        let mut saved: [libc::sigaction; FORWARDED.len()] = unsafe { mem::zeroed() };
        let handler: extern "C" fn(c_int, *mut siginfo_t, *mut c_void) = on_signal;
        for (index, &signal) in FORWARDED.iter().enumerate() {
            // SAFETY: as above; the handler only touches atomics and calls kill, both
            // async-signal-safe, and the old action is kept to restore.
            let installed = unsafe {
                let mut action: libc::sigaction = mem::zeroed();
                action.sa_sigaction = handler as libc::sighandler_t;
                action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(signal, &action, &mut saved[index])
            };
            if installed != 0 {
                let error = io::Error::last_os_error();
                restore(&saved[..index]);
                return Err(error);
            }
        }
        Ok(Self {
            _lock: lock,
            saved: Some(saved),
        })
    }

    /// A signal that came before the command started.
    pub(crate) fn pending(&self) -> Option<c_int> {
        match PENDING.load(SeqCst) {
            0 => None,
            signal => Some(signal),
        }
    }

    /// The command started: forward to it from now on, and what came meanwhile.
    pub(crate) fn started(&self, pid: u32) {
        let Ok(pid) = i32::try_from(pid) else {
            return;
        };
        CHILD.store(pid, SeqCst);
        let pending = PENDING.swap(0, SeqCst);
        if pending != 0 {
            // SAFETY: the command is not reaped yet, so the pid is still its own.
            unsafe { libc::kill(pid, pending) };
        }
    }

    /// The command exited and is not reaped yet: stop forwarding before its pid can be
    /// reused, and put the old handlers back.
    pub(crate) fn finished(&mut self) {
        CHILD.store(-1, SeqCst);
        if let Some(saved) = self.saved.take() {
            restore(&saved);
        }
    }
}

impl Drop for Forwarding {
    fn drop(&mut self) {
        self.finished();
        CHILD.store(0, SeqCst);
        PENDING.store(0, SeqCst);
    }
}

fn restore(saved: &[libc::sigaction]) {
    for (action, &signal) in saved.iter().zip(&FORWARDED) {
        // SAFETY: puts back an action sigaction itself returned.
        unsafe { libc::sigaction(signal, action, ptr::null_mut()) };
    }
}

extern "C" fn on_signal(signal: c_int, info: *mut siginfo_t, _: *mut c_void) {
    let errno = Errno::save();
    let sent = sent_by_a_process(signal, info);
    // Recorded first, then the pid read: whichever of this and `started` comes second
    // forwards it, exactly once.
    PENDING.store(signal, SeqCst);
    let pid = CHILD.load(SeqCst);
    if pid > 0 {
        let pending = PENDING.swap(0, SeqCst);
        if pending != 0 && sent {
            // SAFETY: kill is async-signal-safe; the command is not reaped while pid > 0.
            unsafe { libc::kill(pid, pending) };
        }
    }
    errno.restore();
}

/// Linux says who sent a signal: `si_code` is at most 0 when a process did, `SI_KERNEL` for
/// the terminal's, which the command got too. Elsewhere SIGTERM and SIGHUP are forwarded, and
/// SIGINT and SIGQUIT are left to the terminal.
#[cfg(target_os = "linux")]
fn sent_by_a_process(_: c_int, info: *mut siginfo_t) -> bool {
    // SAFETY: with SA_SIGINFO the kernel passes a valid siginfo.
    !info.is_null() && unsafe { (*info).si_code } <= 0
}

#[cfg(not(target_os = "linux"))]
fn sent_by_a_process(signal: c_int, _: *mut siginfo_t) -> bool {
    signal == libc::SIGTERM || signal == libc::SIGHUP
}

/// A handler must leave `errno` as it found it.
struct Errno(c_int);

impl Errno {
    fn save() -> Self {
        // SAFETY: the thread's errno location is always valid.
        Self(unsafe { *location() })
    }

    fn restore(self) {
        // SAFETY: as above.
        unsafe { *location() = self.0 };
    }
}

#[cfg(target_os = "linux")]
unsafe fn location() -> *mut c_int {
    // SAFETY: always valid for the calling thread.
    unsafe { libc::__errno_location() }
}

#[cfg(target_os = "macos")]
unsafe fn location() -> *mut c_int {
    // SAFETY: always valid for the calling thread.
    unsafe { libc::__error() }
}

/// Keeps the values this process holds off disk and away from other processes of the
/// user while it works: no core dump (`RLIMIT_CORE` 0) and, on Linux, not dumpable, so
/// a crash writes nothing and no same-user ptrace or `/proc/PID/mem` read reaches it.
/// It stays so: the CLI exits soon after. Returns the core limit it had, which a command
/// it starts gets back ([`crate::run`]); the hard limit is kept so that can be done.
pub(crate) fn protect() -> Option<libc::rlimit> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: plain system calls on this process with initialized arguments.
    unsafe {
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_DUMPABLE, 0 as libc::c_ulong);
        if libc::getrlimit(libc::RLIMIT_CORE, &mut limit) != 0 {
            let none = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            libc::setrlimit(libc::RLIMIT_CORE, &none);
            return None;
        }
        let off = libc::rlimit {
            rlim_cur: 0,
            rlim_max: limit.rlim_max,
        };
        libc::setrlimit(libc::RLIMIT_CORE, &off);
    }
    Some(limit)
}

/// Exits as the command did: with its code, or killed by its signal, so the caller's shell
/// sees what it would have seen running the command itself. Flushes stdout and stderr first;
/// a signal's core dump is turned off, as this process held values. Call it once everything
/// holding a value has been dropped: destructors do not run.
pub fn exit_with(status: std::process::ExitStatus) -> ! {
    use std::{io::Write, os::unix::process::ExitStatusExt};
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    let Some(signal) = status.signal().filter(|&signal| signal > 0) else {
        std::process::exit(1);
    };
    // SAFETY: plain system calls on this process; the action and set are initialized
    // before use.
    unsafe {
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_DUMPABLE, 0 as libc::c_ulong);
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        let mut action: libc::sigaction = mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(signal, &action, ptr::null_mut());
        let mut set: libc::sigset_t = mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, signal);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, ptr::null_mut());
        libc::raise(signal);
    }
    // Still here: the signal does not end a process.
    std::process::exit(128 + signal)
}
