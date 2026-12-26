//! Copies the log to the coordinator, on a thread of its own: what changed after the place the copy
//! says it stands at, a batch at a time, so a break or a day offline needs nothing special. It
//! sleeps until the log changes or the link comes up. A person's log goes to nobody.
//!
//! Deletions are told ahead of the rest, so they wait neither for a long first copy nor for room on
//! a full disk. The harness's own files come last ([`super::files`]).

use super::{
    files::{Files, Way},
    forget,
};
use anyhow::Context;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};
use vendetta_base::link::{Link, ask, link};
use vendetta_message_log::{Error, Log, Stands, Want};

/// What comes shortly after a change goes with it.
const GATHER: Duration = Duration::from_secs(2);
/// After a failure, doubled up to the longest; a new link is tried at once.
const AGAIN: Duration = Duration::from_secs(5);
const LONGEST: Duration = Duration::from_secs(10 * 60);
/// A batch: changes, and the bytes their rows say after which it ends.
const CHANGES: usize = 500;
const BYTES: usize = 512 * 1024;
const CALL: Duration = Duration::from_secs(60);
/// The coordinator is a small computer: it rests as long as it worked, and three times as long
/// after a piece of a file, which leaves the link to others too.
const LOG_REST: u32 = 1;
const FILES_REST: u32 = 3;
const LONGEST_REST: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Wake {
    changed: bool,
    linked: bool,
    files: bool,
}

vendetta_instance::instance_local! {
    static WAKE: (Mutex<Wake>, Condvar) = (Mutex::new(Wake::default()), Condvar::new());
}
vendetta_instance::instance_local! {
    /// The log its keeper has open.
    static OPEN: Mutex<Weak<Mutex<Log>>> = Mutex::new(Weak::new());
}

fn wake(what: impl FnOnce(&mut Wake)) {
    what(&mut WAKE.0.lock().unwrap_or_else(|poison| poison.into_inner()));
    WAKE.1.notify_all();
}

/// The link to the coordinator came up.
pub fn linked() {
    wake(|wake| wake.linked = true);
}

/// There is something to copy, or to hear from the coordinator.
pub fn changed() {
    wake(|wake| wake.changed = true);
}

pub(super) fn files_changed() {
    wake(|wake| wake.files = true);
}

/// `log` is the one to copy from.
pub(super) fn opened(log: &Arc<Mutex<Log>>) {
    *OPEN.lock().unwrap_or_else(|poison| poison.into_inner()) = Arc::downgrade(log);
    changed();
}

pub(super) fn start() -> std::io::Result<()> {
    if vendetta_instance::var_os(vendetta_protocol::PERSON_ENV).is_some() {
        return Ok(());
    }
    vendetta_instance::Builder::new()
        .name("message-log-copy".into())
        .spawn(run)
        .map(drop)
}

/// Why a pass ended before all was copied.
pub(super) enum Stop {
    /// Tried again after a while, and at the next link.
    Failed(anyhow::Error),
    /// At the next link only: this coordinator takes no log from this computer.
    Refused,
    Full,
    /// The copy lost the files of some chats.
    Anew,
}

fn run() {
    // Below the worker's other threads, as its keeper is.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
    let mut files = Files::default();
    let gather = vendetta_protocol::timer("MESSAGE_LOG_COPY", GATHER);
    let mut pause: Option<Duration> = None;
    let mut told = String::new();
    let mut told_gone = 0;
    while !vendetta_instance::ended() {
        let woken = rest(pause);
        std::thread::sleep(gather);
        if woken.linked {
            files.ask_again();
            told_gone = 0;
        }
        // The next link wakes it.
        let Some(link) = link() else {
            pause = None;
            continue;
        };
        // Files alone need no word of the log: the coordinator is not asked for nothing.
        let log = pause.is_some() || woken.linked || woken.changed;
        let (next, said) = match pass(&link, &mut files, &mut told_gone, log) {
            // Another copy than before: `pass` went on with it.
            Err(Stop::Anew) => (None, String::new()),
            Ok(()) => (None, String::new()),
            Err(Stop::Refused) => (Some(Duration::MAX), String::new()),
            Err(Stop::Full) => (
                Some(LONGEST),
                "the coordinator's disk is full; the copy waits".into(),
            ),
            Err(Stop::Failed(_)) if link.closed() => (None, String::new()),
            Err(Stop::Failed(error)) => {
                let next = pause.map_or(AGAIN, |pause| pause.saturating_mul(2).min(LONGEST));
                (Some(next), format!("copying to the coordinator: {error:#}"))
            }
        };
        pause = next;
        if !said.is_empty() && said != told {
            eprintln!("Message log: {said}");
        }
        told = said;
    }
}

/// Sleeps until the link comes up, or the log changes, but no sooner than `pause` for that.
fn rest(pause: Option<Duration>) -> Wake {
    let mut wake = WAKE.0.lock().unwrap_or_else(|poison| poison.into_inner());
    match pause {
        None => {
            wake = (WAKE.1)
                .wait_while(wake, |wake| !(wake.changed || wake.linked || wake.files))
                .unwrap_or_else(|poison| poison.into_inner());
        }
        Some(pause) => {
            // A clock's range is less than the longest duration.
            let pause = pause.min(Duration::from_secs(365 * 24 * 60 * 60));
            let waited = WAKE.1.wait_timeout_while(wake, pause, |wake| !wake.linked);
            wake = waited.unwrap_or_else(|poison| poison.into_inner()).0;
        }
    }
    std::mem::take(&mut *wake)
}

/// Copies the log, if that changed, and then the harness's files.
fn pass(
    link: &Arc<Link>,
    files: &mut Files,
    told_gone: &mut i64,
    log: bool,
) -> std::result::Result<(), Stop> {
    if log && copy(link, told_gone)? {
        files.ask_again();
    }
    loop {
        match files.copy(&mut Line { link, told_gone }) {
            Err(Stop::Anew) => files.ask_again(),
            done => return done,
        }
    }
}

impl From<anyhow::Error> for Stop {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

/// The link, for files: behind everything else.
struct Line<'a> {
    link: &'a Arc<Link>,
    told_gone: &'a mut i64,
}

impl Way for Line<'_> {
    type Stop = Stop;

    fn ask(&mut self, method: &str, params: Value) -> std::result::Result<Value, Stop> {
        ask_rested(self.link, method, params, FILES_REST)
    }

    fn first(&mut self) -> std::result::Result<(), Stop> {
        let changed = {
            let mut wake = WAKE.0.lock().unwrap_or_else(|poison| poison.into_inner());
            std::mem::take(&mut wake.changed)
        };
        if changed && copy(self.link, self.told_gone)? {
            return Err(Stop::Anew);
        }
        Ok(())
    }

    fn full(&self) -> Stop {
        Stop::Full
    }
}

/// Copies the log until nothing is left to copy; whether the copy has lost files it had. `told_gone`
/// is the newest deletion told ahead on this link, so that a copy with no room for the rest is not
/// told them all at every pass.
fn copy(link: &Arc<Link>, told_gone: &mut i64) -> std::result::Result<bool, Stop> {
    let mut pass = Pass {
        link,
        told_gone,
        whole: HashSet::new(),
    };
    let mut stands = pass.call("log_at", json!({}))?;
    let mut lost = stands.at.is_none();
    loop {
        while !stands.gone.is_empty() || !stands.again.is_empty() {
            lost |= !stands.again.is_empty();
            stands = pass.settle(&stands)?;
        }
        pass.tell_gone(&stands)?;
        if stands.full {
            return Err(Stop::Full);
        }
        // The log is held while it is read, never while the coordinator is asked.
        let step = {
            let log = open()?;
            let log = lock(&log);
            log.changes(stands.at.as_ref(), CHANGES, BYTES)
        };
        stands = match step {
            Err(Error::Elsewhere(_)) => {
                *pass.told_gone = 0;
                lost = true;
                pass.call("log_anew", json!({}))?
            }
            Err(error) => return Err(failed(error)),
            Ok(step) if !step.changes.is_empty() => {
                let step = serde_json::to_value(step).map_err(failed)?;
                pass.call("log_copy", json!({ "changes": step }))?
            }
            Ok(_) if !stands.wants.is_empty() => {
                for want in &stands.wants {
                    pass.send_file(want)?;
                }
                pass.call("log_at", json!({}))?
            }
            Ok(_) => return Ok(lost),
        };
    }
}

fn failed(error: impl Into<anyhow::Error>) -> Stop {
    Stop::Failed(error.into())
}

fn open() -> std::result::Result<Arc<Mutex<Log>>, Stop> {
    let open = OPEN.lock().unwrap_or_else(|poison| poison.into_inner());
    // Its keeper says when it is open again.
    (open.upgrade())
        .context("the log is not open")
        .map_err(failed)
}

pub(super) fn lock(log: &Mutex<Log>) -> MutexGuard<'_, Log> {
    log.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Asks the coordinator, and rests `times` as long as that took.
fn ask_rested(
    link: &Arc<Link>,
    method: &str,
    params: Value,
    times: u32,
) -> std::result::Result<Value, Stop> {
    let began = Instant::now();
    let answer = ask(link, method, params, CALL).map_err(|error| {
        let said = error.to_string();
        let refused = said.starts_with(vendetta_protocol::rpc::hosts::PROVISIONED_HOST)
            || said.starts_with("Unknown method");
        if refused {
            Stop::Refused
        } else {
            Stop::Failed(error)
        }
    })?;
    std::thread::sleep((began.elapsed() * times).min(LONGEST_REST));
    Ok(answer)
}

struct Pass<'a> {
    link: &'a Arc<Link>,
    told_gone: &'a mut i64,
    /// Files sent to their end: one asked for again is not what its name says.
    whole: HashSet<String>,
}

impl Pass<'_> {
    fn ask(&self, method: &str, params: Value) -> std::result::Result<Value, Stop> {
        ask_rested(self.link, method, params, LOG_REST)
    }

    fn call(&self, method: &str, params: Value) -> std::result::Result<Stands, Stop> {
        serde_json::from_value(self.ask(method, params)?).map_err(failed)
    }

    /// Deletes what was deleted at the coordinator, and sends again what is not to be deleted after
    /// all.
    fn settle(&self, stands: &Stands) -> std::result::Result<Stands, Stop> {
        let log = open()?;
        let known: Vec<String> = {
            let log = lock(&log);
            let known = stands
                .gone
                .iter()
                .filter(|gone| log.chat(&gone.chat).is_ok());
            let named = known.filter_map(|gone| {
                let (harness, session) = (gone.harness.as_ref()?, gone.conversation.as_ref()?);
                Some(vendetta_protocol::conversation_key(
                    "", harness, 0, "", session,
                ))
            });
            named.collect()
        };
        // Said to be heard only once it is noted.
        forget(&known).map_err(failed)?;
        let heard = stands.gone.last().map(|gone| gone.rev);
        for (harness, session) in &stands.again {
            lock(&log).resend(harness, session).map_err(failed)?;
        }
        self.call("log_at", json!({"again": stands.again, "heard": heard}))
    }

    /// Tells the deletions after the place the copy stands at.
    fn tell_gone(&mut self, stands: &Stands) -> std::result::Result<(), Stop> {
        let from = stands.at.as_ref().map_or(0, |at| at.rev);
        loop {
            let gone = {
                let log = open()?;
                let log = lock(&log);
                // One it never was at is replaced first.
                if matches!(
                    log.changes(stands.at.as_ref(), 0, 0),
                    Err(Error::Elsewhere(_))
                ) {
                    return Ok(());
                }
                let after = from.max(*self.told_gone);
                log.gone(after, CHANGES as i64).map_err(failed)?
            };
            let Some(last) = gone.last() else {
                return Ok(());
            };
            let last = last.rev;
            self.ask("log_delete", json!({ "gone": gone }))?;
            *self.told_gone = last;
        }
    }

    fn send_file(&mut self, want: &Want) -> std::result::Result<(), Stop> {
        let mut offset = want.have;
        let again = !self.whole.insert(want.hash.clone());
        loop {
            let part = match again {
                true => None,
                false => {
                    let log = open()?;
                    let log = lock(&log);
                    log.file_part(&want.hash, offset, BYTES as u64)
                        .map_err(failed)?
                }
            };
            let part = part.filter(|part| !part.is_empty());
            let data = part.as_ref().map(|part| STANDARD.encode(part));
            self.ask(
                "log_file",
                json!({"hash": want.hash, "offset": offset, "data": data}),
            )?;
            match part {
                Some(part) if part.len() == BYTES => offset += part.len() as u64,
                _ => return Ok(()),
            }
        }
    }
}
