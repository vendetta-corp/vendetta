//! Copies the log to the coordinator, on a thread of its own: what changed after the place the copy
//! says it stands at, a batch at a time, so a break or a day offline needs nothing special. It
//! sleeps until the log changes or the link comes up. A person's log goes to nobody.
//!
//! Deletions are told ahead of the rest, so they wait neither for a long first copy nor for room on
//! a full disk.

use super::{constant::found, findings::Kind, forget};
use anyhow::Context;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};
use vendetta_base::link::{Link, ask, link};
use vendetta_message_log::{Error, Gone, Log, Position, Stands, Sums, Want};

/// What comes shortly after a change goes with it.
const GATHER: Duration = Duration::from_secs(2);
/// After a failure, doubled up to the longest; a new link is tried at once.
const AGAIN: Duration = Duration::from_secs(5);
const LONGEST: Duration = Duration::from_secs(10 * 60);
/// A batch: changes, and the bytes their rows say after which it ends.
const CHANGES: usize = 500;
const BYTES: usize = 512 * 1024;
const CALL: Duration = Duration::from_secs(60);
/// How long a deletion waits for the log to open.
const OPENS: Duration = Duration::from_secs(60);
/// The chats compared with the copy in one call.
const SUMS: usize = 25;
/// The coordinator is a small computer: it rests as long as it worked.
const LONGEST_REST: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Wake {
    changed: bool,
    linked: bool,
    compare: bool,
}

vendetta_instance::instance_local! {
    static WAKE: (Mutex<Wake>, Condvar) = (Mutex::new(Wake::default()), Condvar::new());
}
vendetta_instance::instance_local! {
    /// The log its keeper has open.
    static OPEN: (Mutex<Weak<Mutex<Log>>>, Condvar) = (Mutex::new(Weak::new()), Condvar::new());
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

/// The copy is to be compared, once it has caught up.
pub(super) fn compare() {
    wake(|wake| {
        wake.changed = true;
        wake.compare = true;
    });
}

/// `log` is the one to copy from.
pub(super) fn opened(log: &Arc<Mutex<Log>>) {
    *OPEN.0.lock().unwrap_or_else(|poison| poison.into_inner()) = Arc::downgrade(log);
    OPEN.1.notify_all();
    changed();
}

/// The log, waited for while a worker just started has yet to open it; none where none was ever
/// kept.
pub(super) fn await_log() -> anyhow::Result<Option<Arc<Mutex<Log>>>> {
    if !super::directory().is_dir() {
        return Ok(None);
    }
    let time = vendetta_protocol::deadline("MESSAGE_LOG_OPEN", OPENS);
    let open = OPEN.0.lock().unwrap_or_else(|poison| poison.into_inner());
    let (open, _) = (OPEN.1)
        .wait_timeout_while(open, time, |open| open.strong_count() == 0)
        .unwrap_or_else(|poison| poison.into_inner());
    open.upgrade()
        .context("The message log is not open")
        .map(Some)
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
enum Stop {
    /// Tried again after a while, and at the next link.
    Failed(anyhow::Error),
    /// At the next link only: this coordinator takes no log from this computer.
    Refused,
    Full,
}

fn run() {
    let gather = vendetta_protocol::timer("MESSAGE_LOG_COPY", GATHER);
    let mut pause: Option<Duration> = None;
    let mut told = String::new();
    let mut told_gone = 0;
    let mut compare = false;
    while !vendetta_instance::ended() {
        let woke = rest(pause);
        if woke.linked {
            told_gone = 0;
        }
        compare |= woke.compare;
        std::thread::sleep(gather);
        // The next link wakes it.
        let Some(link) = link() else {
            pause = None;
            continue;
        };
        let done = copy(&link, &mut told_gone).and_then(|at| {
            if let Some(at) = at.filter(|_| compare) {
                compare_copy(&link, &at)?;
                compare = false;
            }
            Ok(())
        });
        let (next, said) = match done {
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
                .wait_while(wake, |wake| !(wake.changed || wake.linked))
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

/// Compares the copy with the log, both as they were at `at`, where the copy stands: the chats
/// changed since the last time, and those found to differ then.
fn compare_copy(link: &Arc<Link>, at: &Position) -> std::result::Result<(), Stop> {
    let (from, mut chats) = found(|found| (found.copied().cloned(), found.of(Kind::Copy)));
    let log = open()?;
    chats.extend(lock(&log).changed_after(from.as_ref()).map_err(failed)?);
    let chats: Vec<String> = chats.into_iter().collect();
    for part in chats.chunks(SUMS) {
        let there: Sums = match ask_rested(link, "log_sums", json!({ "chats": part })) {
            // A coordinator that cannot say it yet.
            Err(Stop::Refused) => return Ok(()),
            there => serde_json::from_value(there?).map_err(failed)?,
        };
        if there.at.as_ref() != Some(at) {
            return Ok(());
        }
        same(&lock(&log), at, part, &there).map_err(failed)?;
    }
    found(|found| found.copied_to(at.clone()));
    Ok(())
}

/// Whether each of `chats` has the rows in the log that it has `there`, in a copy that stands at
/// `at`.
pub(super) fn same(
    log: &Log,
    at: &Position,
    chats: &[String],
    there: &Sums,
) -> vendetta_message_log::Result<()> {
    for chat in chats {
        let here = match log.sum(chat) {
            Err(Error::NoChat | Error::Gone) => {
                found(|found| found.forget(chat));
                continue;
            }
            // What changed since is still to be copied: the next time compares it.
            Ok(here) if here.newest > at.rev => continue,
            here => here?,
        };
        // One deleted there is told by the copy itself.
        let wrong = there.chats.get(chat).is_some_and(|there| *there != here);
        found(|found| found.looked(Kind::Copy, chat, wrong, Instant::now()));
    }
    Ok(())
}

/// Copies until nothing is left to copy, and answers where the copy stands. `told_gone` is the
/// newest deletion told ahead on this link, so that a copy with no room for the rest is not told
/// them all at every pass.
fn copy(link: &Arc<Link>, told_gone: &mut i64) -> std::result::Result<Option<Position>, Stop> {
    let mut pass = Pass {
        link,
        told_gone,
        whole: HashSet::new(),
    };
    let mut stands = pass.call("log_at", json!({}))?;
    loop {
        while !stands.gone.is_empty() || !stands.again.is_empty() {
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
            Ok(_) => return Ok(stands.at),
        };
    }
}

fn failed(error: impl Into<anyhow::Error>) -> Stop {
    Stop::Failed(error.into())
}

fn open() -> std::result::Result<Arc<Mutex<Log>>, Stop> {
    // Its keeper says when it is open again.
    opened_log().context("the log is not open").map_err(failed)
}

pub(super) fn opened_log() -> Option<Arc<Mutex<Log>>> {
    let open = OPEN.0.lock().unwrap_or_else(|poison| poison.into_inner());
    open.upgrade()
}

pub(super) fn lock(log: &Mutex<Log>) -> MutexGuard<'_, Log> {
    log.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// The conversations of those of `gone` whose chat the log has. One it cannot say that of is an
/// error: the coordinator would hear that it is deleted here.
pub(super) fn known(log: &Log, gone: &[Gone]) -> vendetta_message_log::Result<Vec<String>> {
    let mut known = Vec::new();
    for gone in gone {
        match log.chat(&gone.chat) {
            Err(Error::NoChat | Error::Gone) => continue,
            chat => chat?,
        };
        if let (Some(harness), Some(session)) = (&gone.harness, &gone.conversation) {
            known.push(vendetta_protocol::conversation_key(
                "", harness, 0, "", session,
            ));
        }
    }
    Ok(known)
}

struct Pass<'a> {
    link: &'a Arc<Link>,
    told_gone: &'a mut i64,
    /// Files sent to their end: one asked for again is not what its name says.
    whole: HashSet<String>,
}

/// Asks the coordinator, and rests.
fn ask_rested(link: &Arc<Link>, method: &str, params: Value) -> std::result::Result<Value, Stop> {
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
    std::thread::sleep(began.elapsed().min(LONGEST_REST));
    Ok(answer)
}

impl Pass<'_> {
    fn ask(&self, method: &str, params: Value) -> std::result::Result<Value, Stop> {
        ask_rested(self.link, method, params)
    }

    fn call(&self, method: &str, params: Value) -> std::result::Result<Stands, Stop> {
        serde_json::from_value(self.ask(method, params)?).map_err(failed)
    }

    /// Deletes what was deleted at the coordinator, and sends again what is not to be deleted after
    /// all.
    fn settle(&self, stands: &Stands) -> std::result::Result<Stands, Stop> {
        let log = open()?;
        let known = known(&lock(&log), &stands.gone).map_err(failed)?;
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
