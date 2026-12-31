//! Copies the log to the coordinator, on a thread of its own: what changed after the place the copy
//! says it stands at, a batch at a time, so a break or a day offline needs nothing special. It
//! sleeps until the log changes or the link comes up. A person's log goes to nobody, and a group in
//! no copy: its keeper alone has it.
//!
//! Deletions are told ahead of the rest, so they wait neither for a long first copy nor for room on
//! a full disk. The harness's own files come last ([`super::files`]), and hold up nothing of the log
//! when they fail.

use super::{
    constant::{found, now_ms},
    files::{Files, Way},
    findings::Kind,
    forget, inbox,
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
use vendetta_message_log::{Error, Gone, Log, Position, Stands, Sums, Want};
use vendetta_protocol::rpc::group_chats::HARNESS as GROUP;

/// What comes shortly after a change goes with it: a big read's, and what is being said now.
const GATHER: Duration = Duration::from_secs(2);
const GATHER_SAID: Duration = Duration::from_millis(200);
/// After a failure, doubled up to the longest; a new link is tried at once.
const AGAIN: Duration = Duration::from_secs(5);
const LONGEST: Duration = Duration::from_secs(10 * 60);
const YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);
/// A batch: changes, and the bytes their rows say after which it ends.
const CHANGES: usize = 500;
const BYTES: usize = 512 * 1024;
const CALL: Duration = Duration::from_secs(60);
/// How long a deletion waits for the log to open.
const OPENS: Duration = Duration::from_secs(60);
/// The chats compared with the copy in one call.
const SUMS: usize = 25;
/// The coordinator is a small computer: it rests as long as it worked, and three times as long
/// after a piece of a file, which leaves the link to others too.
const LOG_REST: u32 = 1;
const FILES_REST: u32 = 3;
const LONGEST_REST: Duration = Duration::from_secs(5);
/// The most bytes of files a second, however fast the link: the first copy takes hours unnoticed.
const FILES_RATE: u32 = 500_000;

#[derive(Default)]
struct Wake {
    changed: bool,
    /// By what is said now, not by reading transcripts in.
    said: bool,
    linked: bool,
    files: bool,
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

/// There is something to copy, or to hear from the coordinator; `said` just now, it goes sooner.
pub fn changed(said: bool) {
    wake(|wake| {
        wake.changed = true;
        wake.said |= said;
    });
}

pub(super) fn files_changed() {
    wake(|wake| wake.files = true);
}

/// The copy is to be compared, once it has caught up.
pub(super) fn compare(now: Instant) {
    let wanted = vendetta_base::enrollment::worker_id().is_some();
    found(|found| found.ask_copy(wanted, link().is_some(), now));
    changed(false);
}

/// `log` is the one to copy from.
pub(super) fn opened(log: &Arc<Mutex<Log>>) {
    *OPEN.0.lock().unwrap_or_else(|poison| poison.into_inner()) = Arc::downgrade(log);
    OPEN.1.notify_all();
    changed(false);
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
pub(super) enum Stop {
    /// Tried again after a while, and at the next link.
    Failed(anyhow::Error),
    /// At the next link only: this coordinator takes no log from this computer.
    Refused,
    Full,
    /// The copy lost the files of some chats.
    Anew,
}

/// The log, or the harness's files: when it goes again after a failure, and what was said of that.
#[derive(Default)]
struct Turn {
    /// With how long that was put off.
    again: Option<(Instant, Duration)>,
    told: String,
}

impl Turn {
    fn due(&self) -> bool {
        self.again.is_none_or(|(at, _)| at <= Instant::now())
    }

    /// Takes how it went on a link that is `closed` by now: then the next one wakes it.
    fn went(&mut self, done: std::result::Result<(), Stop>, closed: bool, full: &str) {
        let (next, said) = match done {
            // Another copy than before: `pass` went on with it.
            Ok(()) | Err(Stop::Anew) => (None, String::new()),
            Err(Stop::Refused) => (Some(Duration::MAX), String::new()),
            Err(Stop::Full) => (Some(LONGEST), full.to_owned()),
            Err(Stop::Failed(_)) if closed => (None, String::new()),
            Err(Stop::Failed(error)) => {
                let last = self.again.map(|(_, last)| last);
                let next = last.map_or(
                    vendetta_protocol::timer("MESSAGE_LOG_COPY_AGAIN", AGAIN),
                    |last| last.saturating_mul(2).min(LONGEST),
                );
                (Some(next), format!("copying to the coordinator: {error:#}"))
            }
        };
        // A clock's range is less than the longest duration.
        self.again = next.map(|next| (Instant::now() + next.min(YEAR), next));
        if !said.is_empty() && said != self.told {
            eprintln!("Message log: {said}");
        }
        self.told = said;
    }
}

fn run() {
    // Below the worker's other threads, as its keeper is.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
    let mut files = Files::default();
    let gather = vendetta_protocol::timer("MESSAGE_LOG_COPY", GATHER);
    let (mut log, mut own) = (Turn::default(), Turn::default());
    let mut told_gone = 0;
    let mut last = Weak::new();
    while !vendetta_instance::ended() {
        let woken = rest(&log, &own);
        std::thread::sleep(match woken.said && log.again.is_none() {
            true => gather.min(GATHER_SAID),
            false => gather,
        });
        // The next link wakes it.
        let Some(link) = link() else {
            (log.again, own.again) = (None, None);
            continue;
        };
        // One that came up since is new all the same: the copy knows no chat before its log.
        let linked = woken.linked || last.as_ptr() != Arc::as_ptr(&link);
        last = Arc::downgrade(&link);
        if linked {
            files.ask_again();
            told_gone = 0;
        }
        // Files alone need no word of the log: the coordinator is not asked for nothing.
        let changed = log.again.is_some() || linked || woken.changed;
        let due = (linked || own.due()) && !super::files::hold_all();
        let (copied, sent) = pass(&link, &mut files, &mut told_gone, changed, due);
        let closed = link.closed();
        log.went(
            copied,
            closed,
            "the coordinator's disk is full; the copy waits",
        );
        if let Some(sent) = sent {
            let full = "the coordinator's disk has no room for session files; they wait";
            own.went(sent, closed, full);
        }
    }
}

/// Sleeps until there is something to do. After the log failed that is a new link, or its time;
/// files that wait hold up nothing of the log.
fn rest(log: &Turn, own: &Turn) -> Wake {
    let until = log.again.or(own.again).map(|(at, _)| at);
    let mut wake = WAKE.0.lock().unwrap_or_else(|poison| poison.into_inner());
    loop {
        let ready = wake.linked
            || log.again.is_none() && (wake.changed || wake.files && own.again.is_none());
        let left = until.map(|until| until.saturating_duration_since(Instant::now()));
        if ready || left.is_some_and(|left| left.is_zero()) {
            return std::mem::take(&mut *wake);
        }
        wake = match left {
            None => WAKE.1.wait(wake),
            Some(left) => (WAKE.1.wait_timeout(wake, left))
                .map(|(wake, _)| wake)
                .map_err(|poison| std::sync::PoisonError::new(poison.into_inner().0)),
        }
        .unwrap_or_else(|poison| poison.into_inner());
    }
}

/// Copies the log, if that `changed`, and then the harness's files, if they are `due`; how each
/// went, the files only when they had their turn.
fn pass(
    link: &Arc<Link>,
    files: &mut Files,
    told_gone: &mut i64,
    changed: bool,
    due: bool,
) -> (
    std::result::Result<(), Stop>,
    Option<std::result::Result<(), Stop>>,
) {
    if changed {
        match copy_whole(link, told_gone) {
            Ok(true) => files.ask_again(),
            Ok(false) => {}
            Err(stop) => return (Err(stop), None),
        }
    }
    if !due {
        return (Ok(()), None);
    }
    let mut line = Line {
        link,
        told_gone,
        log_failed: false,
    };
    loop {
        match files.copy(&mut line) {
            Err(Stop::Anew) => files.ask_again(),
            Err(stop) if line.log_failed => return (Err(stop), None),
            sent => return (Ok(()), Some(sent)),
        }
    }
}

impl From<anyhow::Error> for Stop {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

/// How long a piece of so many bytes takes, with its rest, at the least.
fn files_rest(bytes: usize) -> Duration {
    Duration::from_secs(bytes as u64) / FILES_RATE
}

/// The link, for files: behind everything else.
struct Line<'a> {
    link: &'a Arc<Link>,
    told_gone: &'a mut i64,
    /// What ended the pass was the log, which went first.
    log_failed: bool,
}

impl Way for Line<'_> {
    type Stop = Stop;

    fn ask(&mut self, method: &str, params: Value) -> std::result::Result<Value, Stop> {
        let least = files_rest(params["data"].as_str().map_or(0, str::len));
        let began = Instant::now();
        let answer = ask_rested(self.link, method, params, FILES_REST)?;
        std::thread::sleep(least.saturating_sub(began.elapsed()));
        Ok(answer)
    }

    fn said(&mut self, chat: &str) -> std::result::Result<i64, Stop> {
        let last = inbox::log().and_then(|log| lock(&log).last_written(chat));
        Ok(last.map_err(anyhow::Error::from)?)
    }

    fn first(&mut self) -> std::result::Result<(), Stop> {
        let changed = {
            let mut wake = WAKE.0.lock().unwrap_or_else(|poison| poison.into_inner());
            std::mem::take(&mut wake.changed)
        };
        if !changed {
            return Ok(());
        }
        match copy_whole(self.link, self.told_gone) {
            Ok(false) => Ok(()),
            Ok(true) => Err(Stop::Anew),
            Err(stop) => {
                self.log_failed = true;
                Err(stop)
            }
        }
    }

    fn full(&self) -> Stop {
        Stop::Full
    }
}

/// Copies the log, and compares the copy when that was asked for. One that cannot be compared is
/// copied all the same, and asked for again at the next look.
fn copy_whole(link: &Arc<Link>, told_gone: &mut i64) -> std::result::Result<bool, Stop> {
    let done = copy(link, told_gone);
    match &done {
        Ok(_) => {
            let asked = found(|found| {
                found.copy_goes(false);
                found.copy_asked()
            });
            if asked {
                let _ = compare_copy(|chats| {
                    let there = ask_rested(link, "log_sums", json!({ "chats": chats }), LOG_REST)?;
                    serde_json::from_value(there).map_err(failed)
                });
            }
        }
        Err(Stop::Refused) => found(|found| found.copy_goes(true)),
        Err(_) => {}
    }
    done
}

/// Compares the copy with the log, both as they were where the copy stands: the chats changed since
/// the last time, and those found to differ or passed over then. `ask` has the copy's sums of some
/// chats; where it fails, the next time goes on.
pub(super) fn compare_copy(
    mut ask: impl FnMut(&[String]) -> std::result::Result<Sums, Stop>,
) -> std::result::Result<(), Stop> {
    let (from, mut chats) = found(|found| {
        let mut chats = found.of(Kind::Copy);
        chats.append(&mut found.missed_of(Kind::Copy));
        (found.copied().cloned(), chats)
    });
    let log = open()?;
    chats.extend(lock(&log).changed_after(from.as_ref()).map_err(failed)?);
    let chats: Vec<String> = {
        let log = lock(&log);
        // A group has no copy to compare.
        let is_group = |chat: &String| log.chat(chat).is_ok_and(|chat| chat.harness == GROUP);
        chats.into_iter().filter(|chat| !is_group(chat)).collect()
    };
    let mut began = false;
    // Asked of no chat, it says where it stands.
    for part in chats
        .chunks(SUMS)
        .chain(chats.is_empty().then_some(&[][..]))
    {
        let there = ask(part)?;
        let at = there.at.clone().context("the copy stands nowhere")?;
        let log = lock(&log);
        // An error where the log is another one by now.
        log.changes(Some(&at), 0, 0).map_err(failed)?;
        if !std::mem::replace(&mut began, true) {
            found(|found| found.copy_compares(at.clone(), &chats));
        }
        same(&log, &at, part, &there).map_err(failed)?;
        drop(log);
        found(|found| found.save());
    }
    found(|found| found.copy_compared(now_ms()));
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
            Ok(here) if here.newest > at.rev => {
                found(|found| found.missed(Kind::Copy, chat));
                continue;
            }
            here => here?,
        };
        // One deleted there is told by the copy itself.
        let wrong = there.chats.get(chat).is_some_and(|there| *there != here);
        found(|found| found.looked(Kind::Copy, chat, wrong, Instant::now()));
    }
    Ok(())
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
        while !stands.gone.is_empty() {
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
            Ok(mut step) if !step.changes.is_empty() => {
                step.leave_out(GROUP);
                let step = serde_json::to_value(step).map_err(failed)?;
                let before = stands.at.as_ref().map(|at| at.rev);
                let stands = pass.call("log_copy", json!({ "changes": step }))?;
                // Refused over and over, it goes nowhere.
                if stands.at.as_ref().map(|at| at.rev) > before {
                    found(|found| found.copy_goes(false));
                }
                stands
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
    // Its keeper says when it is open again.
    opened_log().context("the log is not open").map_err(failed)
}

pub(in crate::agents) fn opened_log() -> Option<Arc<Mutex<Log>>> {
    let open = OPEN.0.lock().unwrap_or_else(|poison| poison.into_inner());
    open.upgrade()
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
            known.push(vendetta_protocol::logged_key(harness, session));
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

impl Pass<'_> {
    fn ask(&self, method: &str, params: Value) -> std::result::Result<Value, Stop> {
        ask_rested(self.link, method, params, LOG_REST)
    }

    fn call(&self, method: &str, params: Value) -> std::result::Result<Stands, Stop> {
        serde_json::from_value(self.ask(method, params)?).map_err(failed)
    }

    /// Deletes what was deleted at the coordinator.
    fn settle(&self, stands: &Stands) -> std::result::Result<Stands, Stop> {
        let log = open()?;
        let known = known(&lock(&log), &stands.gone).map_err(failed)?;
        // Said to be heard only once it is noted.
        forget(&known).map_err(failed)?;
        let heard = stands.gone.last().map(|gone| gone.rev);
        self.call("log_at", json!({"heard": heard}))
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
            let gone: Vec<_> = (gone.into_iter())
                .filter(|gone| gone.harness.as_deref() != Some(GROUP))
                .collect();
            if !gone.is_empty() {
                self.ask("log_delete", json!({ "gone": gone }))?;
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fast_link_sends_files_no_faster_than_the_limit() {
        assert_eq!(
            files_rest(FILES_RATE as usize / 4),
            Duration::from_millis(250)
        );
        assert_eq!(files_rest(0), Duration::ZERO);
    }

    #[test]
    fn files_that_wait_hold_up_nothing_of_the_log() {
        let failed = || Err(Stop::Failed(anyhow::anyhow!("no")));
        let soon = |turn: &mut Turn| {
            turn.again.as_mut().unwrap().0 = Instant::now() + Duration::from_millis(50);
        };
        let (mut log, mut own) = (Turn::default(), Turn::default());
        own.went(failed(), false, "");
        assert_eq!(own.again.unwrap().1, AGAIN);
        own.went(failed(), false, "");
        assert_eq!(own.again.unwrap().1, AGAIN * 2);
        assert!(!own.due());
        // A new message goes at once, and the files still wait.
        changed(false);
        assert!(rest(&log, &own).changed);
        assert!(!own.due());
        // More files wake nothing before their time.
        files_changed();
        soon(&mut own);
        let began = Instant::now();
        let woken = rest(&log, &own);
        assert!(woken.files && !woken.changed && began.elapsed() >= Duration::from_millis(30));
        assert!(own.due());
        // After the log failed, only its own time or a new link.
        log.went(failed(), false, "");
        soon(&mut log);
        changed(false);
        assert!(rest(&log, &own).changed && log.due());
        log.went(Err(Stop::Refused), false, "");
        linked();
        assert!(rest(&log, &own).linked);
        // On a link that closed it waits for the next.
        log.went(failed(), true, "");
        assert!(log.again.is_none());
    }
}
