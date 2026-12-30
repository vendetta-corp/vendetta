//! Typed control of an agent's terminal by what its screen shows, so nothing is
//! reported done that the agent never took. For a harness that tells of its
//! input only there (agy): an interrupt typed step by step, read after each
//! key, and a typed prompt confirmed. For one that tells what has its
//! terminal's keys (`terminal_holds`, Codex): what holds them, the key that
//! stops its turn, and a paste of Vendetta's own that stayed unsent, taken back.

use crate::agents::discovery::Agent;
use crate::agents::prompts::Proof;
use crate::terminals::terminal::{Input, Pane, Terminal};
use anyhow::{Context, Result, bail};
use std::{
    cell::Cell,
    collections::HashMap,
    fmt,
    ops::{Deref, DerefMut},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_harness::native::{Holds, InterruptStep, Typed};
use vendetta_protocol::InputBlockReason;
use vendetta_terminal::KeyPress;

/// How long a caller waits for another pane typing sequence before failing
/// with [`Busy`]: past [`INTERRUPT_WAIT`] so queued input rides out a normal
/// screen interrupt, without blocking forever on a wedged lock.
pub const LOCK_WAIT: Duration = Duration::from_secs(22);
/// Short bound for the owner's Stop to preempt or outwait a typed send when
/// no paste is running.
pub const STOP_LOCK_WAIT: Duration = Duration::from_secs(4);
/// Maximum extra wait while an active terminal paste (`target.submit`) is in
/// flight, bounded past `vendetta_terminal::rpc::INPUT_TIMEOUT` (10 s).
pub const PASTE_WAIT: Duration = Duration::from_secs(11);
const POST_PASTE_GRACE: Duration = Duration::from_secs(1);
/// How long an interrupt may take in all: a turn's end, then each task killed.
const INTERRUPT_WAIT: Duration = Duration::from_secs(20);
/// How long one key's effect may take to show.
const STEP_WAIT: Duration = Duration::from_secs(3);
/// How long a typed prompt may take to show where it went.
const TYPED_WAIT: Duration = Duration::from_secs(8);
/// How long a prompt may sit unsent in the prompt box before Enter again.
const UNSENT_GRACE: Duration = Duration::from_millis(1500);
const POLL: Duration = Duration::from_millis(100);
/// The transcript is looked at once in this many looks at the screen.
const PROOF_EVERY: u32 = 3;
/// How long a typed command's changed screen shows no answer before it counts
/// as taken.
const COMMAND_SETTLE: Duration = Duration::from_secs(2);

fn harness(agent: &Agent) -> Option<crate::agents::harness_link::HarnessLink> {
    crate::agents::harness::of(agent)
        .screen_prompts
        .then(|| crate::agents::harness_link::link(agent.provider.as_str()).ok())
        .flatten()
}

fn press(key: &str) -> KeyPress {
    KeyPress {
        key: key.into(),
        ctrl: false,
        alt: false,
        shift: false,
    }
}

/// What [`interrupt`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// Its harness leaves the interrupt to Ctrl+C.
    Leaves,
    /// The pane's typing lock did not clear before the stop bound expired.
    Busy,
    /// Nothing was typed: why the screen allows no stop.
    Refused(String),
    /// Nothing was typed: its screen could not be read.
    Unread,
    /// Its first key went; the rest go on their own thread.
    Sent,
}

/// Returned when a pane's typing lock stayed held past the caller's deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

impl fmt::Display for Busy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The pane is busy with another key sequence")
    }
}

impl std::error::Error for Busy {}

#[derive(Clone)]
struct LockEntry {
    preempted: Arc<AtomicBool>,
    preemptable: bool,
    typing_since: Option<Instant>,
}

#[derive(Default)]
struct LockTable {
    locks: HashMap<(String, String), LockEntry>,
    stop_waiters: HashMap<(String, String), usize>,
}

/// Per-pane typing locks (`(server, pane_id)`): held from the first key of a
/// screen interrupt until its `screen-interrupt` thread finishes, and taken by
/// every path that types into a pane so no prompt, command, dialog answer, or
/// second interrupt interleaves with `/tasks`, `k`, or `Esc`.
#[derive(Default)]
struct PaneLocks {
    table: Mutex<LockTable>,
    freed: Condvar,
}

vendetta_instance::instance_local! {
    static PANE_LOCKS: Arc<PaneLocks> = Arc::new(PaneLocks::default());
}

/// Owned RAII guard for one pane's typing lock; dropping it wakes any waiter.
pub struct TypingLock {
    locks: Arc<PaneLocks>,
    key: (String, String),
    preempted: Arc<AtomicBool>,
}

/// Marks an active `target.submit` paste on the pane's [`TypingLock`] so an
/// arriving Stop waits for the paste (up to [`PASTE_WAIT`]) instead of failing
/// `Busy` mid-paste.
pub struct TypingGuard {
    locks: Arc<PaneLocks>,
    key: (String, String),
}

thread_local! {
    /// Whether this thread holds a [`PaneLocks`] table lock; locking it again
    /// would wait on itself forever.
    static HOLDS_TABLE: Cell<bool> = const { Cell::new(false) };
}

/// The pane-lock table, locked by this thread. Locking it again on the same
/// thread panics instead of hanging; every Drop that edits the table goes
/// through a `Held` its owner already has or takes one of its own.
struct Held<'a> {
    guard: Option<MutexGuard<'a, LockTable>>,
    freed: &'a Condvar,
}

impl PaneLocks {
    fn hold(&self) -> Held<'_> {
        assert!(
            !HOLDS_TABLE.get(),
            "pane-lock table locked twice on one thread"
        );
        let guard = self
            .table
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        HOLDS_TABLE.set(true);
        Held {
            guard: Some(guard),
            freed: &self.freed,
        }
    }
}

impl Held<'_> {
    /// Releases the table until [`PaneLocks::freed`] fires or `wait` passes.
    fn wait(&mut self, wait: Duration) {
        let guard = self.guard.take().expect("held table");
        let (guard, _) = self
            .freed
            .wait_timeout(guard, wait)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.guard = Some(guard);
    }
}

impl Deref for Held<'_> {
    type Target = LockTable;
    fn deref(&self) -> &LockTable {
        self.guard.as_ref().expect("held table")
    }
}

impl DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut LockTable {
        self.guard.as_mut().expect("held table")
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.guard = None;
        HOLDS_TABLE.set(false);
    }
}

impl Drop for TypingGuard {
    fn drop(&mut self) {
        let mut table = self.locks.hold();
        if let Some(entry) = table.locks.get_mut(&self.key) {
            entry.typing_since = None;
        }
        drop(table);
        self.locks.freed.notify_all();
    }
}

impl TypingLock {
    /// Whether an owner Stop requested this pane so an in-progress confirm or
    /// prompt clear can yield at once.
    pub fn preempted(&self) -> bool {
        self.preempted.load(Ordering::Acquire)
    }

    /// Marks this lock as actively executing `target.submit` until the
    /// returned [`TypingGuard`] drops.
    pub fn typing(&self) -> TypingGuard {
        let mut table = self.locks.hold();
        if let Some(entry) = table.locks.get_mut(&self.key) {
            entry.typing_since = Some(Instant::now());
        }
        TypingGuard {
            locks: self.locks.clone(),
            key: self.key.clone(),
        }
    }
}

impl Drop for TypingLock {
    fn drop(&mut self) {
        self.locks.hold().locks.remove(&self.key);
        self.locks.freed.notify_all();
    }
}

/// A Stop's place in the pane's queue, counted in
/// [`LockTable::stop_waiters`] while it waits; it leaves the queue through
/// the table lock it waits with, so no path drops it while holding that lock.
struct StopWait<'a> {
    table: Held<'a>,
    key: Option<(String, String)>,
}

impl Drop for StopWait<'_> {
    fn drop(&mut self) {
        let Some(key) = self.key.take() else { return };
        if let Some(count) = self.table.stop_waiters.get_mut(&key) {
            *count -= 1;
            if *count == 0 {
                self.table.stop_waiters.remove(&key);
            }
        }
        self.table.freed.notify_all();
    }
}

fn pane_key(pane: &Pane) -> (String, String) {
    (pane.server.clone(), pane.id.clone())
}

/// Acquires `pane`'s typing lock within [`LOCK_WAIT`], returning [`Busy`] if
/// the deadline passes while another sequence holds it.
pub fn lock_pane(pane: &Pane) -> std::result::Result<TypingLock, Busy> {
    lock_pane_within(pane, LOCK_WAIT)
}

/// Acquires `pane`'s typing lock within `wait`, yielding to any pending Stop.
pub fn lock_pane_within(pane: &Pane, wait: Duration) -> std::result::Result<TypingLock, Busy> {
    acquire_pane_lock(pane, wait, Duration::ZERO, true, false)
}

/// Acquires `pane`'s typing lock for an owner Stop within [`STOP_LOCK_WAIT`]
/// (or up to [`PASTE_WAIT`] while an active paste is running), preempting any
/// preemptable holder.
pub fn stop_lock_pane(pane: &Pane) -> std::result::Result<TypingLock, Busy> {
    stop_lock_pane_within_paste(pane, STOP_LOCK_WAIT, PASTE_WAIT)
}

/// Acquires `pane`'s typing lock for an owner Stop within `wait` (extending up
/// to `paste_wait` while a [`TypingGuard`] is active).
pub fn stop_lock_pane_within(pane: &Pane, wait: Duration) -> std::result::Result<TypingLock, Busy> {
    stop_lock_pane_within_paste(pane, wait, PASTE_WAIT.max(wait))
}

/// Like [`stop_lock_pane_within`], with an explicit bound `paste_wait` for an
/// active paste.
pub fn stop_lock_pane_within_paste(
    pane: &Pane,
    wait: Duration,
    paste_wait: Duration,
) -> std::result::Result<TypingLock, Busy> {
    acquire_pane_lock(pane, wait, paste_wait, false, true)
}

fn acquire_pane_lock(
    pane: &Pane,
    wait: Duration,
    paste_wait: Duration,
    preemptable: bool,
    is_stop: bool,
) -> std::result::Result<TypingLock, Busy> {
    let locks = PANE_LOCKS.clone();
    let key = pane_key(pane);
    let mut base_deadline = Instant::now() + wait;
    let mut typing_cap: Option<Instant> = None;
    let mut table = locks.hold();
    if is_stop {
        *table.stop_waiters.entry(key.clone()).or_insert(0) += 1;
    }
    let mut queued = StopWait {
        table,
        key: is_stop.then(|| key.clone()),
    };
    let table = &mut queued.table;
    loop {
        let mut deadline = base_deadline;
        if is_stop && let Some(entry) = table.locks.get(&key) {
            if entry.preemptable {
                entry.preempted.store(true, Ordering::Release);
            }
            if let Some(started) = entry.typing_since {
                let bound = started + paste_wait;
                typing_cap = Some(bound);
                deadline = deadline.max(bound);
            } else if let Some(cap) = typing_cap.take() {
                // Keep a short unwind grace once `TypingGuard` drops so the
                // sender can observe `preempted()` and release the lock.
                base_deadline = base_deadline.max((Instant::now() + POST_PASTE_GRACE).min(cap));
                deadline = base_deadline;
            }
        }
        let blocked_by_stop = !is_stop && table.stop_waiters.get(&key).copied().unwrap_or(0) > 0;
        if !blocked_by_stop && !table.locks.contains_key(&key) {
            let preempted = Arc::new(AtomicBool::new(false));
            table.locks.insert(
                key.clone(),
                LockEntry {
                    preempted: preempted.clone(),
                    preemptable,
                    typing_since: None,
                },
            );
            return Ok(TypingLock {
                locks: locks.clone(),
                key,
                preempted,
            });
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Busy);
        }
        table.wait(remaining);
    }
}

/// Acquires `pane`'s typing lock if no other typing sequence holds it now.
pub fn try_lock_pane(pane: &Pane) -> Option<TypingLock> {
    let locks = PANE_LOCKS.clone();
    let key = pane_key(pane);
    let mut table = locks.hold();
    if table.locks.contains_key(&key) || table.stop_waiters.get(&key).copied().unwrap_or(0) > 0 {
        return None;
    }
    let preempted = Arc::new(AtomicBool::new(false));
    table.locks.insert(
        key.clone(),
        LockEntry {
            preempted: preempted.clone(),
            preemptable: false,
            typing_since: None,
        },
    );
    Some(TypingLock {
        locks: locks.clone(),
        key,
        preempted,
    })
}

/// Acquires `pane`'s typing lock into `slot` if not already held by the caller.
pub fn ensure_pane_lock(
    slot: &mut Option<TypingLock>,
    pane: &Pane,
) -> std::result::Result<(), Busy> {
    if slot.is_none() {
        *slot = Some(lock_pane(pane)?);
    }
    Ok(())
}

/// Interrupts `agent` as its harness reads its screen, step by step. Only
/// the first key is typed before this returns, so no caller waits on a stop
/// that kills background tasks one by one; the steps after it run on their
/// own thread until its harness reads nothing running, holding the pane's
/// typing lock until it finishes. Preempts a typed send confirming on screen
/// and waits up to [`STOP_LOCK_WAIT`] before returning [`Stop::Busy`].
pub fn interrupt(
    agent: &Agent,
    pane: &Pane,
    host: std::sync::Arc<dyn Terminal>,
    input: Box<dyn Input>,
) -> Result<Stop> {
    let Some(link) = harness(agent).filter(|_| !pane.dead) else {
        return Ok(Stop::Leaves);
    };
    let Ok(lock) = stop_lock_pane(pane) else {
        return Ok(Stop::Busy);
    };
    let step_of = move |screen: &str| link.get().interrupt_step(screen).ok().flatten();
    let (id, pane) = (
        format!("{} pid {}", agent.provider.as_str(), agent.pid),
        pane.clone(),
    );
    interrupt_locked(
        id,
        lock,
        move || host.capture(&pane, 0),
        step_of,
        input,
        (INTERRUPT_WAIT, STEP_WAIT, POLL),
    )
}

fn interrupt_locked(
    id: String,
    lock: TypingLock,
    capture: impl Fn() -> Result<String> + Send + 'static,
    step_of: impl Fn(&str) -> Option<InterruptStep> + Send + 'static,
    input: Box<dyn Input>,
    waits: (Duration, Duration, Duration),
) -> Result<Stop> {
    let Ok(screen) = capture() else {
        return Ok(Stop::Unread);
    };
    let Some(step) = step_of(&screen) else {
        return Ok(Stop::Leaves);
    };
    match &step {
        InterruptStep::Done => return Ok(Stop::Refused("nothing runs on its screen".into())),
        InterruptStep::Stuck { reason } => return Ok(Stop::Refused(reason.clone())),
        InterruptStep::Key { .. } | InterruptStep::Submit { .. } => {}
    }
    type_step(&*input, &step)?;
    vendetta_instance::Builder::new()
        .name("screen-interrupt".into())
        .spawn(move || {
            let _lock = lock;
            let left = finish(
                screen,
                step,
                capture,
                step_of,
                |step| type_step(&*input, step),
                waits,
            );
            if let Err(error) = left {
                eprintln!("vendetta: interrupting {id} left it running: {error:#}");
            }
        })?;
    Ok(Stop::Sent)
}

fn type_step(input: &dyn Input, step: &InterruptStep) -> Result<()> {
    match step {
        InterruptStep::Key { key } => input.key(press(key)),
        InterruptStep::Submit { text } => input.submit(text),
        InterruptStep::Done | InterruptStep::Stuck { .. } => Ok(()),
    }
}

/// The steps after `step`, just typed on `screen`, until the screen reads
/// nothing running; an error says what is left running and why. Waits are
/// (in all, for one key's effect, between reads).
fn finish(
    mut screen: String,
    mut step: InterruptStep,
    capture: impl Fn() -> Result<String>,
    step_of: impl Fn(&str) -> Option<InterruptStep>,
    type_step: impl Fn(&InterruptStep) -> Result<()>,
    (total, step_wait, poll): (Duration, Duration, Duration),
) -> Result<()> {
    let deadline = Instant::now() + total;
    let mut unanswered = 0;
    loop {
        // Its effect shows as a new screen.
        let typed_at = Instant::now();
        let mut next = capture()?;
        while next == screen && typed_at.elapsed() < step_wait {
            std::thread::sleep(poll);
            next = capture()?;
        }
        // Each key gets the screen a moment to settle.
        std::thread::sleep(poll * 3);
        next = capture()?;
        unanswered = if next == screen { unanswered + 1 } else { 0 };
        let Some(following) = step_of(&next) else {
            bail!("its harness no longer reads the screen");
        };
        if unanswered >= 2 {
            bail!("the agent did not answer {step:?}");
        }
        match &following {
            InterruptStep::Done => return Ok(()),
            InterruptStep::Stuck { reason } => bail!("{reason}"),
            _ if Instant::now() >= deadline => bail!("out of time: {following:?} was next"),
            _ => type_step(&following)?,
        }
        (screen, step) = (next, following);
    }
}

/// Whether `agent`'s screen shows something an interrupt stops, though its
/// status says it is not running: a background task its last turn left.
pub fn runs_on_screen(agent: &Agent, pane: Option<&Pane>, host: &dyn Terminal) -> bool {
    let Some(pane) = crate::agents::dialogs::live(pane) else {
        return false;
    };
    let Some(link) = harness(agent) else {
        return false;
    };
    host.capture(pane, 0)
        .ok()
        .and_then(|screen| link.get().interrupt_step(&screen).ok().flatten())
        .is_some_and(|step| {
            matches!(
                step,
                InterruptStep::Key { .. } | InterruptStep::Submit { .. }
            )
        })
}

/// Whether a queued reading is the prompt just typed: more queued rows could
/// be it than before it was typed, so an earlier queued send sharing its
/// start, or rows a narrow pane cuts short, never confirm a lost one.
fn queued_now(typed: &Typed, was: &Typed) -> bool {
    let rows = |typed: &Typed| match typed {
        Typed::Queued { rows } => *rows,
        _ => 0,
    };
    rows(typed) > rows(was)
}

/// What has the keys of `agent`'s terminal now, and whether its prompt holds
/// `text`, as its harness reads the screen; none when it cannot tell. An error,
/// with its `InputBlockReason`, when the screen was not read.
pub fn holds(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    text: &str,
) -> Result<Option<Holds>> {
    Ok(holds_each(agent, pane, host, &[text])?.swap_remove(0))
}

/// [`holds`] for each of `texts`, off one reading of the screen.
fn holds_each(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    texts: &[&str],
) -> Result<Vec<Option<Holds>>> {
    let pane = crate::agents::dialogs::live(pane).context(InputBlockReason::NoTerminal)?;
    let screen = host.screen(pane).context(InputBlockReason::ScreenUnread)?;
    crate::agents::harness_link::link(agent.provider.as_str())
        .and_then(|link| {
            let screen = crate::terminals::screen::drawn(&screen);
            let holds = |text: &&str| link.get().holds(&screen, text);
            texts.iter().map(holds).collect()
        })
        .context(InputBlockReason::HarnessUnavailable)
}

/// Why nothing may be typed where `holds` was read; none for its empty prompt.
pub fn blocks(holds: Option<&Holds>) -> Option<InputBlockReason> {
    match holds {
        Some(Holds::Empty) => None,
        Some(Holds::Text | Holds::Draft { .. }) => Some(InputBlockReason::TerminalDraft),
        Some(Holds::Approval) => Some(InputBlockReason::Approval),
        Some(Holds::View(_)) => Some(InputBlockReason::TerminalPrompt),
        None => Some(InputBlockReason::TerminalUnknown),
    }
}

/// The fewest characters a draft starts a cut paste by to be what is left of it.
const OWN_START: usize = 12;

/// What Vendetta pasted into a prompt, which may stand there unsent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsent {
    pub text: String,
    /// Only its start may be left there.
    pub cut: bool,
}

impl Unsent {
    /// Whether that is what the prompt `holds`, asked about its text.
    fn stands(&self, holds: Option<&Holds>) -> bool {
        matches!(holds, Some(Holds::Text))
            || self.cut && matches!(holds, Some(Holds::Draft { starts: 1.., .. }))
    }

    /// The same of a prompt others typed in since: a few characters of it may
    /// be their own.
    fn stood(&self, holds: Option<&Holds>) -> bool {
        self.stands(holds)
            && !matches!(holds, Some(Holds::Draft { starts, .. }) if *starts < OWN_START)
    }
}

vendetta_instance::instance_local! {
    /// What Vendetta pasted into a pane's prompt and left there unsent, by its
    /// terminal and id, until that prompt is seen empty. Never written down.
    static UNSENT: Mutex<HashMap<(String, String), Unsent>> = Mutex::new(HashMap::new());
}

/// `unsent`, pasted into `pane`, may stand in its prompt.
pub fn left_unsent(pane: &Pane, unsent: Unsent) {
    UNSENT.lock().unwrap().insert(pane_key(pane), unsent);
}

/// Vendetta's own text in the prompt of `agent`'s pane: a paste left there
/// unsent, or prompts a stopped turn never read, which its harness put back.
/// None where it is empty, or holds the owner's own draft.
pub fn unsent(agent: &Agent, pane: &Pane, host: &dyn Terminal) -> Option<Unsent> {
    let mut left: Vec<Unsent> = UNSENT
        .lock()
        .unwrap()
        .get(&pane_key(pane))
        .cloned()
        .into_iter()
        .collect();
    if let Some(prompts) = crate::agents::prompts::installed() {
        let prompts = prompts.lock().unwrap_or_else(|held| held.into_inner());
        let returned = prompts.unread(agent.pid).into_iter();
        left.extend(returned.map(|text| Unsent { text, cut: false }));
    }
    if left.is_empty() {
        return None;
    }
    let texts: Vec<&str> = left.iter().map(|left| left.text.as_str()).collect();
    let holds = holds_each(agent, Some(pane), host, &texts).ok()?;
    if holds.contains(&Some(Holds::Empty)) {
        emptied(agent, pane);
        return None;
    }
    let at = (0..left.len()).find(|at| left[*at].stood(holds[*at].as_ref()))?;
    Some(left.swap_remove(at))
}

/// The prompt of `agent`'s pane is empty: what Vendetta left there is gone.
fn emptied(agent: &Agent, pane: &Pane) {
    UNSENT.lock().unwrap().remove(&pane_key(pane));
    if let Some(prompts) = crate::agents::prompts::installed() {
        let mut prompts = prompts.lock().unwrap_or_else(|held| held.into_inner());
        prompts.taken_out(agent.pid);
    }
}

/// Whether all that `agent`'s prompt holds, by `holds` just read, is Vendetta's
/// own ([`unsent`]), which the next send takes back: no draft of the owner's.
pub(crate) fn holds_unsent(
    agent: &Agent,
    pane: &Pane,
    host: &dyn Terminal,
    holds: Option<&Holds>,
) -> bool {
    match holds {
        Some(Holds::Empty) => {
            emptied(agent, pane);
            false
        }
        Some(Holds::Draft { .. }) => unsent(agent, pane, host).is_some(),
        _ => false,
    }
}

/// How long a paste may take to take back, and the keys between two looks.
/// `VENDETTA_TEST_TAKE_BACK_MS` in a test.
const TAKE_BACK: Duration = Duration::from_secs(5);
const KILLS: usize = 8;

/// What became of a paste to take back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakenBack {
    /// The prompt is empty.
    Yes,
    /// Nothing was typed: the prompt holds something else, or is not known to.
    No,
    /// Some of it may be left.
    Part,
}

/// Clears the prompt where it holds just `unsent`, by keys that do nothing in a
/// view that opens meanwhile. A look or a key that fails is tried again.
pub fn take_back(
    target: &dyn Input,
    holds: impl Fn(&str) -> Result<Option<Holds>>,
    unsent: &Unsent,
) -> TakenBack {
    let mut left = unsent.clone();
    let deadline = Instant::now() + vendetta_protocol::deadline("TAKE_BACK", TAKE_BACK);
    let mut typed = TakenBack::No;
    loop {
        let now = holds(&left.text).ok().flatten();
        if left.stands(now.as_ref()) {
            // Before the cursor, a line at a time, then after it.
            for kill in std::iter::repeat_n('u', KILLS).chain(['k']) {
                if target.key(KeyPress::ctrl(kill)).is_err() {
                    break;
                }
            }
            (typed, left.cut) = (TakenBack::Part, true);
        } else if typed == TakenBack::No {
            return typed;
        } else if now == Some(Holds::Empty) {
            return TakenBack::Yes;
        }
        if Instant::now() >= deadline {
            return typed;
        }
        std::thread::sleep(POLL / 2);
    }
}

/// The key that stops the turn in `agent`'s pane where its harness names no
/// step of its own, or why none does: with something open there it would only
/// close that, and Ctrl+C would only clear a draft in its prompt. Esc over a
/// draft may only close a list under it, or leave an insert mode: what it did
/// is to be seen.
pub fn stop_key(
    agent: &Agent,
    pane: &Pane,
    host: &dyn Terminal,
) -> std::result::Result<KeyPress, InputBlockReason> {
    if !crate::agents::harness::of(agent).terminal_holds {
        return Ok(KeyPress::ctrl('c'));
    }
    let holds = holds(agent, Some(pane), host, "").map_err(InputBlockReason::from_error)?;
    // Only spaces are a draft too.
    if let Some(Holds::Draft { command: false, .. } | Holds::Text) = holds {
        return Ok(KeyPress::plain("escape"));
    }
    blocks(holds.as_ref()).map_or(Ok(KeyPress::ctrl('c')), Err)
}

/// Where a typed prompt was before it was typed, for [`confirm`] to tell
/// an identical earlier one from it; `None` for a harness that cannot tell.
/// An error, with its `InputBlockReason`, when that is not known: nothing may
/// be typed.
pub fn before(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    text: &str,
) -> Result<Option<(String, Typed)>> {
    let (Some(pane), Some(link)) = (crate::agents::dialogs::live(pane), harness(agent)) else {
        return Ok(None);
    };
    let screen = crate::agents::dialogs::screen_of(pane, host)?;
    let typed = link
        .get()
        .typed(&screen, text)
        .context(InputBlockReason::HarnessUnavailable)?;
    Ok(typed.map(|typed| (screen, typed)))
}

/// Confirms `text`, just typed into `agent`'s prompt and submitted, was
/// taken: its screen shows it queued or as its newest prompt. Still in its
/// prompt, it is submitted once more; still there, or nowhere, the error
/// says so, unless its transcript, the `proof`, has it, alone or behind the
/// words that surely stood in its prompt. `before` is [`before`]'s reading;
/// without one nothing is checked.
/// Yields at once when `typing_lock` is preempted by an owner Stop.
pub fn confirm(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    input: &dyn Input,
    (text, proof): (&str, Option<&Proof>),
    before: Option<(String, Typed)>,
    typing_lock: Option<&TypingLock>,
) -> Result<()> {
    let (Some((earlier, was)), Some(pane), Some(link)) = (before, pane, harness(agent)) else {
        return Ok(());
    };
    let standing = proof.and_then(|_| link.get().standing(&earlier).ok().flatten());
    let whole = standing.map(|standing| standing + text);
    confirm_with(
        text,
        (earlier, was),
        || host.capture(pane, 0),
        |screen| link.get().typed(screen, text),
        || input.key(press("enter")),
        || proof.is_some_and(|proof| proof.shown(whole.as_deref())),
        ConfirmTiming {
            typing_lock,
            wait: TYPED_WAIT,
            poll: POLL,
        },
    )
}

struct ConfirmTiming<'a> {
    typing_lock: Option<&'a TypingLock>,
    wait: Duration,
    poll: Duration,
}

fn confirm_with(
    text: &str,
    (earlier, was): (String, Typed),
    capture: impl Fn() -> Result<String>,
    typed_of: impl Fn(&str) -> Result<Option<Typed>>,
    reenter: impl Fn() -> Result<()>,
    proven: impl Fn() -> bool,
    timing: ConfirmTiming<'_>,
) -> Result<()> {
    let ConfirmTiming {
        typing_lock,
        wait,
        poll,
    } = timing;
    let command = text.trim_start().starts_with('/');
    let started = Instant::now();
    let mut unsent_since: Option<Instant> = None;
    let mut unshown_since: Option<Instant> = None;
    let mut entered = false;
    let mut proof_due = started;
    loop {
        if typing_lock.is_some_and(TypingLock::preempted) {
            bail!("Interrupted while confirming the input");
        }
        let screen = capture()?;
        // A screen it no longer reads (a picker the prompt opened) took it; a
        // failed reading is no answer.
        let Some(typed) = typed_of(&screen)? else {
            return Ok(());
        };
        let new = typed != was || screen != earlier;
        match &typed {
            // Queued rows that could be it, cut short or sharing its start
            // with an earlier one: one more than before it was typed is it.
            Typed::Queued { .. } if queued_now(&typed, &was) => {
                return Ok(());
            }
            // An identical earlier prompt shows the same: a new screen is this one.
            Typed::Submitted if new => {
                return Ok(());
            }
            Typed::Rejected(why) if new => {
                let name = text.split_whitespace().next().unwrap_or(text);
                bail!("The agent refused {name}: {why}");
            }
            // A command that redraws its screen (`/clear`) leaves no line of
            // its own: a changed screen that shows none for a while took it.
            Typed::Absent if command && screen != earlier => {
                if unshown_since.get_or_insert_with(Instant::now).elapsed() >= COMMAND_SETTLE {
                    return Ok(());
                }
            }
            Typed::InPrompt => {
                let since = *unsent_since.get_or_insert_with(Instant::now);
                if !entered
                    && since.elapsed() >= UNSENT_GRACE
                    && !typing_lock.is_some_and(TypingLock::preempted)
                {
                    reenter()?;
                    entered = true;
                    unsent_since = None;
                }
            }
            _ => {
                unsent_since = None;
                if Instant::now() >= proof_due {
                    if proven() {
                        return Ok(());
                    }
                    proof_due = Instant::now() + poll * PROOF_EVERY;
                }
            }
        }
        if typing_lock.is_some_and(TypingLock::preempted) {
            bail!("Interrupted while confirming the input");
        }
        if started.elapsed() >= wait {
            // Echoed, its answer slow: it took the command.
            if typed == Typed::Answering {
                return Ok(());
            }
            let what = if command {
                text.split_whitespace().next().unwrap_or(text)
            } else {
                "the message"
            };
            bail!(
                "The agent did not take {what}: {}",
                if typed == Typed::InPrompt {
                    "it sits unsent in its prompt"
                } else {
                    "its screen shows no sign of it"
                }
            );
        }
        std::thread::sleep(poll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// How long a pane-lock test may run before it counts as hung.
    const LOCK_TEST_DEADLINE: Duration = Duration::from_secs(20);

    /// Runs a pane-lock test on its own thread and fails it past
    /// [`LOCK_TEST_DEADLINE`], so a lock waiting on itself fails the run
    /// instead of hanging it.
    fn within_deadline(body: impl FnOnce() + Send + 'static) {
        let (done, finished) = std::sync::mpsc::channel();
        let runner = vendetta_instance::spawn(move || {
            body();
            let _ = done.send(());
        });
        match finished.recv_timeout(LOCK_TEST_DEADLINE) {
            Ok(()) => runner.join().unwrap(),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                std::panic::resume_unwind(runner.join().unwrap_err())
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!(
                    "pane-lock test still running after {LOCK_TEST_DEADLINE:?}: a lock waits on itself"
                )
            }
        }
    }

    #[test]
    fn locking_the_pane_table_again_on_one_thread_panics_instead_of_hanging() {
        within_deadline(|| {
            let pane = test_pane("/tmp/t.sock,1,1,boot", "%13");
            let lock = lock_pane(&pane).unwrap();
            let held = PANE_LOCKS.hold();
            let again = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(lock)));
            assert!(again.is_err(), "a TypingLock dropped under the table lock");
            drop(held);
            // A Stop gives up its place in the queue through the lock it holds.
            let other = test_pane("/tmp/t.sock,1,1,boot", "%14");
            let _held = lock_pane(&other).unwrap();
            assert_eq!(
                stop_lock_pane_within_paste(&other, Duration::from_millis(5), Duration::ZERO).err(),
                Some(Busy)
            );
            assert!(
                !PANE_LOCKS
                    .hold()
                    .stop_waiters
                    .contains_key(&pane_key(&other))
            );
        });
    }

    const QUICK: (Duration, Duration, Duration) = (
        Duration::from_secs(5),
        Duration::from_millis(20),
        Duration::from_millis(1),
    );

    #[test]
    fn a_queued_send_is_confirmed_only_by_one_more_row_that_could_be_it() {
        let queued = |rows| Typed::Queued { rows };
        assert!(queued_now(&queued(1), &Typed::Absent));
        // An earlier queued send with the same start: still one row, lost.
        assert!(!queued_now(&queued(1), &queued(1)));
        assert!(queued_now(&queued(2), &queued(1)));
        assert!(!queued_now(&Typed::Absent, &Typed::Absent));
    }

    fn key(key: &str) -> InterruptStep {
        InterruptStep::Key { key: key.into() }
    }

    /// Each key typed moves the screen on; the steps after the first run
    /// until it reads nothing running, and one it cannot finish says what
    /// was left.
    #[test]
    fn the_steps_after_the_first_run_until_nothing_runs() {
        let at = RefCell::new(0usize);
        let typed = RefCell::new(Vec::new());
        let screens = ["turn", "task list", "task killed", "idle"];
        let steps = |screen: &str| {
            Some(match screen {
                "turn" => key("escape"),
                "task list" => key("k"),
                "task killed" => key("escape"),
                _ => InterruptStep::Done,
            })
        };
        finish(
            "turn".into(),
            key("escape"),
            || Ok(screens[(*at.borrow() + 1).min(3)].to_owned()),
            steps,
            |step| {
                typed.borrow_mut().push(format!("{step:?}"));
                *at.borrow_mut() += 1;
                Ok(())
            },
            QUICK,
        )
        .unwrap();
        assert_eq!(typed.borrow().len(), 2, "k, then Esc closing the list");
        // A screen that cannot go on says why.
        let stuck = finish(
            "turn".into(),
            key("escape"),
            || Ok("draft".to_owned()),
            |_| {
                Some(InterruptStep::Stuck {
                    reason: "a draft sits in its prompt".into(),
                })
            },
            |_| Ok(()),
            QUICK,
        );
        assert_eq!(stuck.unwrap_err().to_string(), "a draft sits in its prompt");
        // A screen that never answers is no stop.
        let deaf = finish(
            "turn".into(),
            key("escape"),
            || Ok("turn".to_owned()),
            |_| Some(key("escape")),
            |_| Ok(()),
            QUICK,
        );
        assert!(deaf.unwrap_err().to_string().contains("did not answer"));
    }

    fn test_pane(server: &str, id: &str) -> Pane {
        Pane {
            server: server.into(),
            session: "$0".into(),
            session_name: "work".into(),
            managed_project: None,
            attached: false,
            activity: 0,
            window: "@0".into(),
            window_index: 0,
            window_name: "agy".into(),
            window_active: true,
            id: id.into(),
            index: 0,
            active: true,
            pid: 42,
            command: "agy".into(),
            title: "agy".into(),
            title_fixed: false,
            cwd: "/tmp".into(),
            dead: false,
            program: None,
            agents: Vec::new(),
        }
    }

    struct LogInput {
        log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        stage: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Input for LogInput {
        fn submit(&self, text: &str) -> Result<()> {
            self.log.lock().unwrap().push(format!("submit:{text}"));
            Ok(())
        }
        fn key(&self, key: KeyPress) -> Result<()> {
            self.log.lock().unwrap().push(format!("key:{}", key.key));
            self.stage.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn paste(&self, text: &str) -> Result<()> {
            self.log.lock().unwrap().push(format!("paste:{text}"));
            Ok(())
        }
    }

    #[test]
    fn a_pane_typing_lock_is_held_until_screen_interrupt_finishes_and_spares_other_panes() {
        within_deadline(|| {
            use std::sync::{
                Arc, Mutex,
                atomic::{AtomicBool, AtomicUsize, Ordering},
                mpsc,
            };
            let pane_a = test_pane("/tmp/t.sock,1,1,boot", "%1");
            let pane_b = test_pane("/tmp/t.sock,1,1,boot", "%2");
            let log = Arc::new(Mutex::new(Vec::new()));
            let stage = Arc::new(AtomicUsize::new(0));
            let (entered_tx, entered_rx) = mpsc::channel();
            let release = Arc::new((Mutex::new(false), Condvar::new()));
            let screens = ["turn", "task list", "task killed", "idle"];
            let capture = {
                let stage = stage.clone();
                let release = release.clone();
                let first = AtomicBool::new(true);
                move || -> Result<String> {
                    if !first.swap(false, Ordering::SeqCst) {
                        let _ = entered_tx.send(());
                        let (done, cv) = &*release;
                        let mut done = done.lock().unwrap();
                        while !*done {
                            done = cv.wait(done).unwrap();
                        }
                    }
                    let out = screens[stage.load(Ordering::SeqCst).min(3)].to_owned();
                    Ok(out)
                }
            };
            let lock = try_lock_pane(&pane_a).expect("initial pane lock");
            let stop = interrupt_locked(
                "agy pid 42".into(),
                lock,
                capture,
                |screen| {
                    Some(match screen {
                        "turn" => key("escape"),
                        "task list" => key("k"),
                        "task killed" => key("escape"),
                        _ => InterruptStep::Done,
                    })
                },
                Box::new(LogInput {
                    log: log.clone(),
                    stage,
                }),
                (
                    Duration::from_secs(5),
                    Duration::from_millis(20),
                    Duration::from_millis(1),
                ),
            )
            .unwrap();
            assert_eq!(stop, Stop::Sent);

            // Wait until the background screen-interrupt thread is actively running.
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(
                try_lock_pane(&pane_a).is_none(),
                "same pane stays locked while screen-interrupt runs"
            );
            assert!(
                try_lock_pane(&pane_b).is_some(),
                "another pane is not blocked by pane A's lock"
            );

            let (waiter_started_tx, waiter_started_rx) = mpsc::channel();
            let waiter_acquired = Arc::new(AtomicBool::new(false));
            let waiter = {
                let pane_a = pane_a.clone();
                let log = log.clone();
                let waiter_acquired = waiter_acquired.clone();
                std::thread::spawn(move || {
                    waiter_started_tx.send(()).unwrap();
                    let _guard = lock_pane(&pane_a).unwrap();
                    waiter_acquired.store(true, Ordering::SeqCst);
                    log.lock().unwrap().push("submit:follow-up".into());
                })
            };
            waiter_started_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            assert!(
                !waiter_acquired.load(Ordering::SeqCst),
                "typed send waits until screen-interrupt finishes"
            );

            // Let the screen-interrupt thread finish /tasks, k, Esc.
            *release.0.lock().unwrap() = true;
            release.1.notify_all();
            waiter.join().unwrap();

            let recorded = log.lock().unwrap().clone();
            assert_eq!(
                recorded,
                ["key:escape", "key:k", "key:escape", "submit:follow-up"]
            );
            // Once both finish, the lock is free again.
            assert!(try_lock_pane(&pane_a).is_some());
        });
    }

    #[test]
    fn a_refused_or_delegated_interrupt_releases_the_pane_lock_at_once() {
        within_deadline(|| {
            let pane = test_pane("/tmp/t.sock,1,1,boot", "%9");
            for step in [
                None,
                Some(InterruptStep::Done),
                Some(InterruptStep::Stuck {
                    reason: "draft".into(),
                }),
            ] {
                let lock = try_lock_pane(&pane).unwrap();
                let result = interrupt_locked(
                    "agy pid 9".into(),
                    lock,
                    || Ok("screen".into()),
                    move |_| step.clone(),
                    Box::new(LogInput {
                        log: Default::default(),
                        stage: Default::default(),
                    }),
                    QUICK,
                )
                .unwrap();
                assert_ne!(result, Stop::Sent);
                assert!(
                    try_lock_pane(&pane).is_some(),
                    "lock released immediately when no thread spawned"
                );
            }
        });
    }

    /// A message longer than the screen, or pasted behind what stood in the
    /// prompt, shows nowhere: its transcript tells. What stands unsent there
    /// was not taken, whatever a transcript has.
    #[test]
    fn what_the_screen_shows_no_sign_of_is_taken_once_the_transcript_has_it() {
        let confirmed = |now: Typed, has_it: bool| {
            let looks = RefCell::new(0);
            confirm_with(
                "a long message",
                ("earlier".into(), Typed::Absent),
                || Ok("working".into()),
                |_| Ok(Some(now.clone())),
                || Ok(()),
                || {
                    *looks.borrow_mut() += 1;
                    has_it && *looks.borrow() == 2
                },
                ConfirmTiming {
                    typing_lock: None,
                    wait: Duration::from_millis(200),
                    poll: Duration::from_millis(1),
                },
            )
        };
        assert!(confirmed(Typed::Absent, true).is_ok());
        assert!(confirmed(Typed::Absent, false).is_err());
        assert!(confirmed(Typed::InPrompt, true).is_err());
    }

    #[test]
    fn lock_pane_within_times_out_and_returns_busy() {
        within_deadline(|| {
            let pane = test_pane("/tmp/t.sock,1,1,boot", "%10");
            let guard = lock_pane(&pane).unwrap();
            assert_eq!(
                lock_pane_within(&pane, Duration::from_millis(10)).err(),
                Some(Busy)
            );
            assert_eq!(
                stop_lock_pane_within(&pane, Duration::from_millis(10)).err(),
                Some(Busy)
            );
            drop(guard);
            assert!(lock_pane_within(&pane, Duration::from_millis(10)).is_ok());
        });
    }

    #[test]
    fn stop_lock_pane_preempts_confirm_and_beats_queued_sends() {
        within_deadline(|| {
            use std::sync::{Arc, Condvar, Mutex, atomic::AtomicBool, mpsc};
            let pane = test_pane("/tmp/t.sock,1,1,boot", "%11");
            let send_lock = lock_pane(&pane).unwrap();
            let (confirm_entered_tx, confirm_entered_rx) = mpsc::channel();
            let confirm_done = Arc::new(AtomicBool::new(false));
            let confirm_thread = {
                let done = confirm_done.clone();
                std::thread::spawn(move || {
                    let _lock = send_lock;
                    let entered = confirm_entered_tx;
                    let sent_once = AtomicBool::new(false);
                    let result = confirm_with(
                        "slow prompt",
                        ("earlier".into(), Typed::Absent),
                        || {
                            if !sent_once.swap(true, Ordering::SeqCst) {
                                let _ = entered.send(());
                            }
                            Ok("earlier".into())
                        },
                        |_| Ok(Some(Typed::Absent)),
                        || Ok(()),
                        || false,
                        ConfirmTiming {
                            typing_lock: Some(&_lock),
                            wait: Duration::from_secs(30),
                            poll: Duration::from_millis(2),
                        },
                    );
                    done.store(true, Ordering::SeqCst);
                    assert!(result.is_err());
                })
            };
            confirm_entered_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap();

            // Another queued send tries to acquire the pane lock while Stop arrives;
            // Stop must take precedence over queued sends once confirm yields.
            let order = Arc::new((Mutex::new(Vec::<&'static str>::new()), Condvar::new()));
            let (queued_started_tx, queued_started_rx) = mpsc::channel();
            let queued = {
                let pane = pane.clone();
                let order = order.clone();
                std::thread::spawn(move || {
                    queued_started_tx.send(()).unwrap();
                    let _lock = lock_pane(&pane).unwrap();
                    order.0.lock().unwrap().push("queued");
                    order.1.notify_all();
                })
            };
            queued_started_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            let started = Instant::now();
            let stop_guard = stop_lock_pane_within(&pane, Duration::from_secs(2)).unwrap();
            assert!(started.elapsed() < Duration::from_secs(1));
            confirm_thread.join().unwrap();
            assert!(confirm_done.load(Ordering::SeqCst));
            order.0.lock().unwrap().push("stop");
            drop(stop_guard);
            queued.join().unwrap();
            assert_eq!(*order.0.lock().unwrap(), ["stop", "queued"]);
        });
    }

    #[test]
    fn stop_lock_pane_waits_for_active_paste_and_bounds_by_paste_wait() {
        within_deadline(|| {
            let pane = test_pane("/tmp/t.sock,1,1,boot", "%12");
            let send_lock = lock_pane(&pane).unwrap();
            let typing = send_lock.typing();
            let started = Instant::now();
            let stop_thread = {
                let pane = pane.clone();
                std::thread::spawn(move || {
                    stop_lock_pane_within_paste(
                        &pane,
                        Duration::from_millis(20),
                        Duration::from_millis(500),
                    )
                })
            };
            // Wait past STOP_LOCK_WAIT (20 ms): Stop must still wait while the paste
            // is active rather than refusing Busy at 20 ms.
            while started.elapsed() < Duration::from_millis(50) {
                assert!(
                    !stop_thread.is_finished(),
                    "stop refused or returned before paste finished"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(send_lock.preempted());
            drop(typing);
            drop(send_lock);
            assert!(stop_thread.join().unwrap().is_ok());

            // A paste exceeding `paste_wait` still bounds Stop with Busy.
            let lock = lock_pane(&pane).unwrap();
            let _typing = lock.typing();
            assert_eq!(
                stop_lock_pane_within_paste(
                    &pane,
                    Duration::from_millis(10),
                    Duration::from_millis(30),
                )
                .err(),
                Some(Busy)
            );
        });
    }
}
