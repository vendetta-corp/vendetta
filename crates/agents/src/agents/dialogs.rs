//! The owner's answer to a dialog an agent's terminal shows that its bridge
//! did not raise (docs/dev/agents.md): typed into the agent's pane as keys,
//! then seen closed by its Mod. One its Mod could not describe is read
//! off the screen (`Blocker`): its numbered options, Esc, or leaving it.
use crate::agents::discovery::Agent;
use crate::agents::screen_answers::{self, Answering, Given};
use crate::terminals::terminal::{KeyPress, Pane, Terminal};
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use vendetta_harness::native::{Blocker, Dialog, DialogAnswer, DialogChoice, DialogKey, Holds};
use vendetta_protocol::InputBlockReason;

/// How long a dialog may take to close once its answer is typed: its Mod
/// looks every half second and closes it after two looks without it.
const CLOSE_WAIT: Duration = Duration::from_secs(6);
/// How long an answer may take to type where each key is seen first, well
/// below what the chats' router waits for it.
const ANSWER_WAIT: Duration = Duration::from_secs(30);
/// Between keys, so the terminal reads each as one; after Enter, long enough
/// for Claude's form to move to its next row (60 ms lost the second Enter).
const KEY_GAP: Duration = Duration::from_millis(60);
const ENTER_GAP: Duration = Duration::from_millis(400);
/// How long a dialog stays drawn before its keys are typed: Claude refuses
/// keys for 150 ms after it paints a dialog, and each refused key restarts that.
/// `VENDETTA_TEST_OPENING_GRACE_MS` in a test.
const OPENING_GRACE: Duration = Duration::from_millis(300);
/// Dialogs that stayed open after an answer was typed, never typed into again.
const MAX_UNCLOSED: usize = 32;
vendetta_instance::instance_local! {
    static UNCLOSED: Mutex<VecDeque<Unclosed>> = Mutex::new(VecDeque::new());
}

struct Unclosed {
    id: String,
    /// The agent's process, by PID and start time.
    whose: (u32, String),
    /// The last reading of its screen was without it.
    missed: bool,
}

/// What came of the owner's answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Typed, and the dialog closed.
    Answered,
    /// Nothing was typed, for this reason.
    Refused(&'static str),
    /// Typed, and the dialog was not seen closing: it is the terminal's from
    /// now on.
    NotClosed,
    /// The owner left it open: nothing typed.
    Left,
    /// Typed into its field and submitted, and the terminal shows that field
    /// still: it did not take it, and can be answered again.
    NotTaken,
}

fn unclosed(id: &str) -> bool {
    UNCLOSED.lock().unwrap().iter().any(|known| known.id == id)
}

fn remember_unclosed(agent: &Agent, start: &str, id: &str) {
    let mut known = UNCLOSED.lock().unwrap();
    known.push_back(Unclosed {
        id: id.to_owned(),
        whose: (agent.pid, start.to_owned()),
        missed: false,
    });
    while known.len() > MAX_UNCLOSED {
        known.pop_front();
    }
}

/// Forgets what the agent's screen no longer shows, now that it shows `open`:
/// asked again, it is another one. A reading that is not `certain` may have
/// been of a screen being drawn, so it takes a second one.
fn forget_closed(agent: &Agent, start: &str, open: Option<&str>, certain: bool) {
    UNCLOSED.lock().unwrap().retain_mut(|known| {
        if known.whose.0 != agent.pid || known.whose.1 != start {
            return true;
        }
        let gone = open != Some(known.id.as_str());
        let forgotten = gone && (certain || known.missed);
        known.missed = gone;
        !forgotten
    });
}

/// `pane` while it is live, whichever terminal it is of: screens are read and
/// keys typed there. An agent outside every terminal has none.
pub(crate) fn live(pane: Option<&Pane>) -> Option<&Pane> {
    pane.filter(|pane| !pane.dead)
}

/// A pane's screen as text; `screen_unread` when it could not be read.
pub(crate) fn screen_of(pane: &Pane, host: &dyn Terminal) -> Result<String> {
    host.capture(pane, 0)
        .context(InputBlockReason::ScreenUnread)
}

/// What holds the agent's terminal, read off `screen` by its harness;
/// `harness_unavailable` when its harness could not be asked.
pub fn blocker(provider: &str, screen: &str) -> Result<Option<Blocker>> {
    crate::agents::harness_link::link(provider)
        .and_then(|link| link.get().blocker(screen))
        .context(InputBlockReason::HarnessUnavailable)
}

fn clear_key_of(provider: &str, screen: &str) -> Option<String> {
    crate::agents::harness::capabilities(provider)
        .screen_prompts
        .then(|| {
            crate::agents::harness_link::link(provider)
                .ok()?
                .get()
                .clear_key(screen)
                .ok()
                .flatten()
        })
        .flatten()
}

/// Whether the agent's harness reads what has its terminal's keys off the
/// screen's cells, and so says for certain when its prompt has them (Codex).
fn reads_holds(agent: &Agent) -> bool {
    crate::agents::harness::of(agent).terminal_holds
}

/// What the owner can answer of what holds the agent's pane now, read off its
/// screen: the same check in every terminal. An error is "not known", with its
/// `InputBlockReason`: it says nothing of what is open there, so no caller
/// takes it for nothing.
pub fn pane_blocker(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<Option<Blocker>> {
    let Some(pane) = live(pane) else {
        return Ok(None);
    };
    Ok(on_screen_now(agent, pane, host)?.blocker)
}

/// One reading of an agent's screen.
#[derive(Default)]
struct Reading {
    blocker: Option<Blocker>,
    /// Why nothing may be typed there.
    held: Option<InputBlockReason>,
    /// It is known what the screen shows, a dialog or not.
    certain: bool,
}

fn on_screen_now(agent: &Agent, pane: &Pane, host: &dyn Terminal) -> Result<Reading> {
    if !reads_holds(agent) {
        let blocker = blocker(agent.provider.as_str(), &screen_of(pane, host)?)?;
        return Ok(Reading {
            held: blocker.as_ref().map(|_| InputBlockReason::TerminalPrompt),
            blocker,
            certain: false,
        });
    }
    use crate::agents::screen_input;
    let holds = screen_input::holds(agent, Some(pane), host, "")?;
    let ours = screen_input::holds_unsent(agent, pane, host, holds.as_ref());
    Ok(Reading {
        held: screen_input::blocks(holds.as_ref()).filter(|_| !ours),
        certain: holds.is_some(),
        blocker: match holds {
            Some(Holds::View(blocker)) => Some(blocker),
            _ => None,
        },
    })
}

/// Why nothing may be typed into the agent's pane now; an error when that is
/// not known.
pub fn held(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<Option<InputBlockReason>> {
    match live(pane) {
        Some(pane) => Ok(on_screen_now(agent, pane, host)?.held),
        None => Ok(None),
    }
}

/// Why nothing may be typed into the agent's terminal once its screen has
/// settled: one read mid-redraw (agy repaints whole after a resize) can lack
/// its prompt for a moment, so a reason counts only once it stays across a
/// second of reads. An error when a read failed: nothing may be typed.
pub fn settled_hold(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<Option<InputBlockReason>> {
    settled(|| held(agent, pane, host), std::thread::sleep)
}

/// Like [`settled_hold`], for read-only checks that must not press keys:
/// treats a dismissible idle prompt (agy's feedback survey that `clear_key`
/// dismisses) as ready rather than blocking sends and readiness checks.
pub fn settled_undismissible_hold(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<Option<InputBlockReason>> {
    if reads_holds(agent) {
        return settled_hold(agent, pane, host);
    }
    let blocker = settled(
        || {
            let Some(pane) = live(pane) else {
                return Ok(None);
            };
            let screen = screen_of(pane, host)?;
            blocker_ignoring_clearable(
                &screen,
                |s| blocker(agent.provider.as_str(), s),
                |s| clear_key_of(agent.provider.as_str(), s),
            )
        },
        std::thread::sleep,
    )?;
    Ok(blocker.map(|_| InputBlockReason::TerminalPrompt))
}

fn blocker_ignoring_clearable(
    screen: &str,
    read_blocker: impl FnOnce(&str) -> Result<Option<Blocker>>,
    clear_key: impl FnOnce(&str) -> Option<String>,
) -> Result<Option<Blocker>> {
    let blocker = read_blocker(screen)?;
    Ok(blocker.filter(|_| clear_key(screen).is_none()))
}

fn settled<T>(
    mut read: impl FnMut() -> Result<Option<T>>,
    sleep: impl Fn(Duration),
) -> Result<Option<T>> {
    let mut held = read()?;
    for _ in 0..4 {
        if held.is_none() {
            break;
        }
        sleep(SETTLE);
        held = read()?;
    }
    Ok(held)
}

/// Clears what holds the agent's idle prompt before input is typed, by the
/// key its harness names for that screen, one that decides nothing for the
/// owner (agy's feedback survey: `0` skips it); waits until its screen holds
/// no clearable prompt or an owner Stop preempts the lock.
pub fn clear_prompt(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    typing_lock: Option<&mut Option<crate::agents::screen_input::TypingLock>>,
) -> std::result::Result<bool, crate::agents::screen_input::Busy> {
    if !crate::agents::harness::of(agent).screen_prompts {
        return Ok(false);
    }
    let Some(pane) = live(pane) else {
        return Ok(false);
    };
    let mut own_lock = None;
    let slot = typing_lock.unwrap_or(&mut own_lock);
    crate::agents::screen_input::ensure_pane_lock(slot, pane)?;
    let lock = slot.as_ref();
    let clear_key = |screen: &str| clear_key_of(agent.provider.as_str(), screen);
    Ok(clear_prompt_with(
        || host.capture(pane, 0).ok(),
        clear_key,
        || host.pin(pane).ok(),
        || lock.is_some_and(crate::agents::screen_input::TypingLock::preempted),
        CLOSE_WAIT,
        Duration::from_millis(100),
    ))
}

fn clear_prompt_with(
    capture: impl Fn() -> Option<String>,
    clear_key: impl Fn(&str) -> Option<String>,
    pin: impl FnOnce() -> Option<Box<dyn crate::terminals::terminal::Input>>,
    preempted: impl Fn() -> bool,
    wait: Duration,
    poll: Duration,
) -> bool {
    if preempted() || capture().and_then(|screen| clear_key(&screen)).is_none() {
        return false;
    }
    let Some(input) = pin() else {
        return false;
    };
    // Re-read right after pinning so a survey that closed meanwhile never
    // takes a stray key into the prompt box.
    if preempted() {
        return false;
    }
    let Some(key) = capture().and_then(|screen| clear_key(&screen)) else {
        return false;
    };
    if input.key(press(&key)).is_err() {
        return false;
    }
    let deadline = Instant::now() + wait;
    while !preempted()
        && capture().is_some_and(|screen| clear_key(&screen).is_some())
        && Instant::now() < deadline
    {
        std::thread::sleep(poll);
    }
    true
}

/// How long apart a blocker is read again before it counts.
const SETTLE: Duration = Duration::from_millis(250);

/// Whether the agent's harness has a Mod that tells of its dialogs; one
/// without is read off its screen alone (Codex).
fn bridged(agent: &Agent) -> bool {
    crate::agents::harness::of(agent).has_mod
}

/// Whether the question the agent asks, if it asks one, is its bridge's to put
/// to the owner; one of a harness with none is a dialog of its terminal's.
pub fn asks_natively(agent: &Agent) -> bool {
    let its = crate::agents::harness::of(agent);
    agent.question_pending && (its.has_mod || its.native_interaction)
}

/// Whether the agent's pane shows that `unseen` asks, which its bridge cannot
/// tell from the progress of the command that may open it: progress is never
/// a choice under that question. An error when that is not known.
pub(crate) fn on_pane(
    unseen: &Dialog,
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<bool> {
    Ok(asks_unseen(
        unseen,
        pane_blocker(agent, pane, host)?.as_ref(),
    ))
}

fn asks_unseen(unseen: &Dialog, blocker: Option<&Blocker>) -> bool {
    match (blocker, &unseen.question) {
        (
            Some(Blocker::Choice {
                question: Some(shown),
                ..
            }),
            Some(question),
        ) => shown.starts_with(question.as_str()),
        _ => false,
    }
}

/// The dialog open in the agent's terminal, as its bridge tells it or names it
/// for the screen to show ([`on_pane`]), or, for a harness with none, as its
/// screen shows one: unfilled. An error when neither could tell.
pub fn open_dialog(
    agent: &Agent,
    start: &str,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<Option<Dialog>> {
    if bridged(agent) {
        return match crate::agents::interactive::inspect(agent, start)? {
            Some(inspection) => inspected(&inspection, agent, pane, host),
            None => Ok(None),
        };
    }
    if asks_natively(agent) {
        return Ok(None);
    }
    let read = pane_blocker(agent, pane, host)?;
    Ok(read.map(|read| screen_dialog(agent, start, &read)))
}

/// What `read` shows, as a dialog still to be filled in from it; its id tells
/// it from the next one with the same options, or none.
fn screen_dialog(agent: &Agent, start: &str, read: &Blocker) -> Dialog {
    let asked = match read {
        Blocker::Choice { question, .. } if reads_holds(agent) => question.clone(),
        Blocker::Field {
            question, error, ..
        } => Some(format!("{question:?}{error:?}")),
        // Its title: the rest changes as it is used, as may a count there.
        Blocker::Panel { name: text } | Blocker::Unknown { text } | Blocker::Pager { text, .. } => {
            let title = text.lines().map(str::trim).find(|line| !line.is_empty());
            title.map(|title| title.replace(|c: char| c.is_ascii_digit(), ""))
        }
        Blocker::Choice { .. } => None,
    };
    let asked = asked.unwrap_or_default();
    let base = Dialog {
        id: format!("{}:{start}:{}:{asked}", agent.pid, agent.session_id),
        header: None,
        question: None,
        options: Vec::new(),
        answer: None,
        asks: false,
    };
    Dialog {
        id: screen_id(&base),
        ..base
    }
}

/// The dialog open now as the owner sees it, and what the very reading it was
/// filled in from showed; an error in its place when the screen of one its
/// bridge tells of could not be read.
struct Look {
    dialog: Dialog,
    read: Result<Option<Blocker>>,
}

/// What is open now, or why nothing may be typed though nothing is.
fn look(
    agent: &Agent,
    start: &str,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<std::result::Result<Look, Option<InputBlockReason>>> {
    if bridged(agent) {
        let Some(dialog) = open_dialog(agent, start, pane, host)? else {
            return Ok(Err(None));
        };
        let read = if dialog.answer.is_none() {
            pane_blocker(agent, pane, host)
        } else {
            Ok(None)
        };
        let shown = read.as_ref().ok().and_then(Option::as_ref);
        let dialog = filled(dialog, shown);
        return Ok(Ok(Look { dialog, read }));
    }
    let Some(pane) = live(pane) else {
        return Ok(Err(None));
    };
    if asks_natively(agent) {
        return Ok(Err(None));
    }
    let now = on_screen_now(agent, pane, host)?;
    let dialog = now
        .blocker
        .as_ref()
        .map(|read| filled(screen_dialog(agent, start, read), Some(read)));
    let id = dialog.as_ref().map(|dialog| dialog.id.as_str());
    forget_closed(agent, start, id, now.certain);
    Ok(match dialog {
        Some(dialog) => Ok(Look {
            dialog,
            read: Ok(now.blocker),
        }),
        None => Err(now.held),
    })
}

/// The open dialog of a bridged agent, by what its bridge just said of it. An
/// error when its bridge names one for the screen to show, and the screen
/// could not be read.
pub fn inspected(
    inspection: &crate::agents::interactive::Inspection,
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<Option<Dialog>> {
    if inspection.dialog.is_some() {
        return Ok(inspection.dialog.clone());
    }
    Ok(match &inspection.unseen {
        Some(unseen) if on_pane(unseen, agent, pane, host)? => Some(unseen.clone()),
        _ => None,
    })
}

/// Whether the owner can answer the dialog `id` from an app: shown in a
/// terminal's pane, and never typed into already.
fn answerable(id: &str, pane: Option<&Pane>) -> bool {
    live(pane).is_some() && !unclosed(id)
}

/// A dialog its bridge could not describe, filled in from what `blocker`
/// reads on the screen; one it described stays as it is.
/// Its id is its bridge's with what the screen offers, so another dialog
/// drawn in its place (a pick that opens a confirmation) is a new one.
fn filled(dialog: Dialog, blocker: Option<&Blocker>) -> Dialog {
    match blocker {
        Some(blocker) if dialog.answer.is_none() => {
            let mut filled = blocker.fill(dialog);
            if filled.answer.is_some() {
                filled.id = screen_id(&filled);
            }
            filled
        }
        _ => dialog,
    }
}

/// 32 hex digits from a dialog's id and its options' labels.
fn screen_id(dialog: &Dialog) -> String {
    let mut text = dialog.id.clone();
    for option in &dialog.options {
        text.push('\n');
        text.push_str(&option.label);
    }
    let hash = |seed: u64| {
        text.bytes().fold(seed, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    format!(
        "{:016x}{:016x}",
        hash(0xcbf2_9ce4_8422_2325),
        hash(0x6c62_272e_07bb_0142)
    )
}

/// What `read_agent_dialog` tells of an agent's terminal.
#[derive(Debug, Default, PartialEq)]
pub struct Open {
    /// The dialog open there, filled in from the screen where its bridge could
    /// not describe it; its answer left out where the owner cannot give one
    /// from an app (no pane, or typed once already).
    pub dialog: Option<Dialog>,
    /// The screen could not be read: the dialog is then only what its bridge
    /// tells, and none is not known to be none.
    pub unread: bool,
    /// Why nothing may be typed there though no dialog is open.
    pub held: Option<InputBlockReason>,
}

pub fn shown(agent: &Agent, start: &str, pane: Option<&Pane>, host: &dyn Terminal) -> Result<Open> {
    let open = match look(agent, start, pane, host) {
        // Only the screen tells of one, and it could not be read.
        Err(error) if unread(&error) => {
            return Ok(Open {
                unread: true,
                ..Open::default()
            });
        }
        open => open?,
    };
    let Look { mut dialog, read } = match open {
        Ok(look) => look,
        Err(held) => {
            return Ok(Open {
                held,
                ..Open::default()
            });
        }
    };
    if !answerable(&dialog.id, pane) || dialog.validate().is_err() {
        dialog.answer = None;
    }
    Ok(Open {
        dialog: Some(dialog),
        unread: read.is_err(),
        held: None,
    })
}

/// Whether `error` is of reading the screen, not of asking its bridge.
fn unread(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref(),
        Some(InputBlockReason::ScreenUnread | InputBlockReason::HarnessUnavailable)
    )
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether `screen` shows `dialog` as Claude Code draws it, so the keys reach
/// it and nothing else: a confirmation's numbered option, or an MCP form.
fn on_screen(dialog: &Dialog, choice: &DialogChoice, screen: &str) -> bool {
    let ticked_on_screen = |ticked: bool| {
        // The field's line as Claude draws it below the title: "Label: Yes",
        // "No", or "not set" (no default).
        let Some((_, form)) = screen.split_once("requests your input") else {
            return false;
        };
        let values: Vec<&str> = form
            .lines()
            .filter_map(|line| Some(line.trim_end().rsplit_once(':')?.1.trim()))
            .filter(|value| matches!(*value, "Yes" | "No" | "not set"))
            .collect();
        values.len() == 1 && (values[0] == "Yes") == ticked
    };
    let screen = words(screen);
    let head = |text: &str| text.chars().take(24).collect::<String>();
    match dialog.answer {
        Some(DialogAnswer::Pick) => {
            let DialogChoice::Option(index) = choice else {
                return false;
            };
            dialog.options.iter().enumerate().all(|(i, option)| {
                screen.contains(&format!("{}. {}", i + 1, head(&words(&option.label))))
            }) && *index < dialog.options.len()
        }
        Some(DialogAnswer::Check { ticked }) => {
            // The box as the answer's keys expect it: Space would untick one
            // ticked in the terminal meanwhile.
            ticked_on_screen(ticked)
                && dialog
                    .header
                    .as_deref()
                    .is_none_or(|server| screen.contains(&head(&words(server))))
        }
        Some(_) => {
            screen.contains("requests your input")
                && dialog
                    .header
                    .as_deref()
                    .is_none_or(|server| screen.contains(&head(&words(server))))
        }
        None => false,
    }
}

fn press(key: &str) -> KeyPress {
    KeyPress {
        key: key.into(),
        ctrl: false,
        alt: false,
        shift: false,
    }
}

/// Types the owner's `choice` into the dialog `dialog_id` the agent shows in
/// its pane, once, and waits for its Mod to see it closed. Refused,
/// typing nothing, unless that dialog is still open, takes that answer, and
/// shows on the pane's screen.
pub fn answer(
    agent: &Agent,
    start: &str,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    dialog_id: &str,
    choice: &DialogChoice,
) -> Result<Outcome> {
    let _typing_lock = match live(pane) {
        Some(pane) => match crate::agents::screen_input::try_lock_pane(pane) {
            Some(lock) => Some(lock),
            None => return Ok(Outcome::Refused("not_on_screen")),
        },
        None => None,
    };
    // The dialog open now, as the owner saw it, and what showed it; an error
    // when that is not known.
    let current = || -> Result<Option<(Dialog, Option<Blocker>)>> {
        let Ok(look) = look(agent, start, pane, host)? else {
            return Ok(None);
        };
        let valid = look.dialog.validate().is_ok();
        let read = look.read?;
        Ok(valid.then_some((look.dialog, read)))
    };
    let dialog = match current() {
        Ok(Some((dialog, _))) if dialog.id == dialog_id => dialog,
        Ok(_) => return Ok(Outcome::Refused("closed")),
        Err(error) => return Ok(Outcome::Refused(not_known(&error))),
    };
    if dialog.answer.is_none() || unclosed(&dialog.id) {
        return Ok(Outcome::Refused("terminal_only"));
    }
    let Ok(keys) = dialog.keys(choice) else {
        return Ok(Outcome::Refused("invalid_answer"));
    };
    if dialog.leaves(choice) {
        return Ok(Outcome::Left);
    }
    let Some(pane) = live(pane) else {
        return Ok(Outcome::Refused("no_terminal"));
    };
    // Nothing comes between the last look at it and its first key.
    let input = host.pin(pane)?;
    let last = std::cell::RefCell::new(None);
    let shown = || {
        if matches!(dialog.answer, Some(DialogAnswer::Screen { .. })) {
            let now = current()?.filter(|(open, _)| open.id == dialog.id);
            let same = now.is_some();
            last.replace(now.and_then(|(_, read)| read));
            return Ok(same);
        }
        Ok(on_screen(&dialog, choice, &screen_of(pane, host)?))
    };
    match drawn_past_grace(shown, std::thread::sleep) {
        Ok(true) => {}
        Ok(false) => return Ok(Outcome::Refused("not_on_screen")),
        Err(error) => return Ok(Outcome::Refused(not_known(&error))),
    }
    // Esc closes the very view just seen; whatever else answers one looks at
    // the screen for each key.
    if reads_holds(agent) && keys != [DialogKey::Escape] {
        let read = last.take();
        let Some(open) = read.filter(|open| screen_answers::gives(open, choice)) else {
            return Ok(Outcome::Refused("not_on_screen"));
        };
        let answering = Answering {
            read: &|text| crate::agents::screen_input::holds(agent, Some(pane), host, text),
            input: &*input,
            ended: &|| crate::agents::discovery::process_start(agent.pid) != start,
            closes_within: vendetta_protocol::deadline("DIALOG_CLOSE", CLOSE_WAIT),
            until: Instant::now() + vendetta_protocol::deadline("DIALOG_ANSWER", ANSWER_WAIT),
        };
        let mut given = Given::Stayed;
        remember_unclosed_on_failure(agent, start, &dialog.id, || {
            given = answering.give(&open, choice)?;
            Ok(())
        })?;
        return Ok(match given {
            Given::Taken => Outcome::Answered,
            Given::NotShown => Outcome::Refused("not_on_screen"),
            Given::Refused => Outcome::NotTaken,
            Given::Stayed => {
                remember_unclosed(agent, start, &dialog.id);
                Outcome::NotClosed
            }
        });
    }
    let closing = match &*last.borrow() {
        Some(Blocker::Pager { key, .. }) => key.to_string(),
        _ => "escape".to_owned(),
    };
    // Once a key is typed the answer is given: any failure after it is the
    // terminal's to settle, never typed again.
    remember_unclosed_on_failure(agent, start, &dialog.id, || {
        for (index, key) in keys.iter().enumerate() {
            if index > 0 {
                std::thread::sleep(if keys[index - 1] == DialogKey::Enter {
                    ENTER_GAP
                } else {
                    KEY_GAP
                });
            }
            match key {
                DialogKey::Char(c) => input.key(press(&c.to_string()))?,
                DialogKey::Enter => input.key(press("enter"))?,
                DialogKey::Down => input.key(press("down"))?,
                DialogKey::Right => input.key(press("right"))?,
                DialogKey::Space => input.key(press(" "))?,
                DialogKey::Text(text) => input.paste(text)?,
                DialogKey::Escape => input.key(press(&closing))?,
            }
        }
        Ok(())
    })?;
    // Closed once a reading shows it gone, or its process ended with it
    // (Codex's "No, quit"), when there may be no screen left to read. One its
    // harness does not know may be half drawn.
    let mut unknown = 0;
    if closes(|| match look(agent, start, Some(pane), host) {
        Ok(Ok(open)) => open.dialog.id != dialog.id,
        Ok(Err(Some(InputBlockReason::TerminalUnknown))) => {
            unknown += 1;
            unknown >= screen_answers::BLANK
        }
        Ok(Err(_)) => true,
        Err(_) => crate::agents::discovery::process_start(agent.pid) != start,
    }) {
        return Ok(Outcome::Answered);
    }
    remember_unclosed(agent, start, &dialog.id);
    Ok(Outcome::NotClosed)
}

/// The option, from 1, of Claude's plan dialog that goes on with the plan in
/// permission mode `mode`: without prompts only where the session was so before
/// it planned, else asking about each edit. None that clears its context, and
/// none of another dialog.
fn plan_option(read: &Blocker, mode: &str) -> Option<usize> {
    let Blocker::Choice {
        question: Some(question),
        options,
        cursor,
        ..
    } = read
    else {
        return None;
    };
    let yes = |at: usize| {
        let label = options.get(at).map(|option| words(&option.label));
        label.is_some_and(|label| label.to_lowercase().starts_with("yes"))
    };
    // On the option that takes words, the key would be one of them.
    if !words(question).ends_with("Would you like to proceed?") || !cursor.is_none_or(yes) {
        return None;
    }
    let named = |what: &str| {
        let label = |at: usize| words(&options[at].label).to_lowercase();
        (0..options.len())
            .find(|&at| yes(at) && label(at).contains(what) && !label(at).contains("clear"))
            .map(|at| at + 1)
    };
    match mode {
        "bypassPermissions" => named("bypass"),
        _ => named("manually approve"),
    }
    .filter(|&option| option <= 9)
}

/// Approves the plan `approval` in its dialog in the agent's pane, where its
/// Mod can only show it: one key, once, while the Mod tells of that very plan
/// and the screen shows its dialog.
pub(super) fn approve_plan(
    agent: &Agent,
    start: &str,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    approval: &str,
    mode: &str,
) -> Result<Outcome> {
    let Some(pane) = live(pane) else {
        return Ok(Outcome::Refused("no_terminal"));
    };
    if unclosed(approval) {
        return Ok(Outcome::Refused("terminal_only"));
    }
    if vendetta_protocol_rt::process::foreground(agent.pid) != Some(true) {
        return Ok(Outcome::Refused("not_on_screen"));
    }
    let Some(_typing_lock) = crate::agents::screen_input::try_lock_pane(pane) else {
        return Ok(Outcome::Refused("not_on_screen"));
    };
    let input = host.pin(pane)?;
    let last = std::cell::Cell::new(None);
    let shown = || {
        let option =
            pane_blocker(agent, Some(pane), host)?.and_then(|read| plan_option(&read, mode));
        let open = crate::agents::interactive::read_approvals(agent, start)?;
        let plan = open.iter().find(|open| open.id == approval);
        // A subagent's plan would have a dialog like it.
        let alone = plan
            .is_some_and(|plan| open.iter().filter(|other| other.tool == plan.tool).count() == 1);
        let same = last
            .replace(option)
            .is_none_or(|before| Some(before) == option);
        Ok(alone && option.is_some() && same)
    };
    match drawn_past_grace(shown, std::thread::sleep) {
        Ok(true) => {}
        Ok(false) => return Ok(Outcome::Refused("not_on_screen")),
        Err(error) => return Ok(Outcome::Refused(not_known(&error))),
    }
    let option = last
        .take()
        .context("The plan's dialog has no such option")?;
    remember_unclosed_on_failure(agent, start, approval, || {
        input.key(press(&option.to_string()))
    })?;
    if closes(
        || match crate::agents::interactive::read_approvals(agent, start) {
            // The plan edited meanwhile has another id, and its dialog is still open.
            Ok(open) => open.iter().all(|open| open.typed.is_none()),
            Err(_) => crate::agents::discovery::process_start(agent.pid) != start,
        },
    ) {
        return Ok(Outcome::Answered);
    }
    remember_unclosed(agent, start, approval);
    Ok(Outcome::NotClosed)
}

/// Whether `gone` says so within [`CLOSE_WAIT`] of the keys.
fn closes(mut gone: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + vendetta_protocol::deadline("DIALOG_CLOSE", CLOSE_WAIT);
    loop {
        if gone() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Closes the read-only panel holding the agent's pane (`/mcp`,
/// settings) with Esc, for the owner's message that arrives meanwhile: only
/// once its screen has shown that panel past Claude's opening grace, and only
/// a panel, never a dialog that asks. Its name once its Mod sees the keys
/// free; `None` when nothing was typed or the panel stayed.
pub fn close_panel(
    agent: &Agent,
    start: &str,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    typing_lock: Option<&mut Option<crate::agents::screen_input::TypingLock>>,
) -> Result<Option<String>> {
    let Some(pane) = live(pane) else {
        return Ok(None);
    };
    let mut own_lock = None;
    crate::agents::screen_input::ensure_pane_lock(typing_lock.unwrap_or(&mut own_lock), pane)?;
    let panel = || -> Result<Option<String>> {
        Ok(match pane_blocker(agent, Some(pane), host)? {
            Some(Blocker::Panel { name }) => Some(name),
            _ => None,
        })
    };
    let Ok(Some(name)) = panel() else {
        return Ok(None);
    };
    let drawn = drawn_past_grace(|| Ok(panel()?.as_ref() == Some(&name)), std::thread::sleep);
    if !matches!(drawn, Ok(true)) {
        return Ok(None);
    }
    host.pin(pane)?.key(press("escape"))?;
    let closed = closes(|| {
        matches!(open_dialog(agent, start, Some(pane), host), Ok(None))
            && matches!(panel(), Ok(None))
    });
    Ok(closed.then_some(name))
}

/// Whether the dialog is drawn, and still is once Claude's opening grace has
/// passed since it was first seen, so the keys typed next are taken; an error
/// when that is not known.
fn drawn_past_grace(
    mut shown: impl FnMut() -> Result<bool>,
    sleep: impl Fn(Duration),
) -> Result<bool> {
    if !shown()? {
        return Ok(false);
    }
    sleep(vendetta_protocol::deadline("OPENING_GRACE", OPENING_GRACE));
    shown()
}

/// The refusal of an answer while it is not known what the terminal shows.
fn not_known(error: &anyhow::Error) -> &'static str {
    match error.downcast_ref() {
        Some(InputBlockReason::ScreenUnread) => "screen_unread",
        _ => "harness_unavailable",
    }
}

fn remember_unclosed_on_failure(
    agent: &Agent,
    start: &str,
    id: &str,
    typing: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let typed = typing();
    if typed.is_err() {
        remember_unclosed(agent, start, id);
    }
    typed
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_harness::native::DialogOption;

    /// What a bridge names for the screen to show is open while the screen asks
    /// it, and never under its command's progress or a screen not read.
    #[test]
    fn a_dialog_its_bridge_cannot_see_is_open_only_while_the_screen_asks_it() {
        let unseen = Dialog {
            answer: None,
            question: Some("Switch model?".into()),
            ..dialog(DialogAnswer::Pick, &[])
        };
        let choice = |question: Option<&str>| Blocker::Choice {
            question: question.map(str::to_owned),
            options: vec![],
            cursor: None,
            words: None,
        };
        for asks in [
            "Switch model?",
            "Switch model?\nA PreModelSwitch hook asked",
        ] {
            assert!(asks_unseen(&unseen, Some(&choice(Some(asks)))), "{asks}");
        }
        for (what, blocker) in [
            ("no screen, or its prompt", None),
            ("another choice", Some(choice(Some("Select model")))),
            ("a choice with no question", Some(choice(None))),
            (
                "hooks running",
                Some(Blocker::Unknown {
                    text: "Running PreModelSwitch hooks\u{2026} (esc to cancel)".into(),
                }),
            ),
            (
                "words of it in something else",
                Some(Blocker::Unknown {
                    text: "Switch model? is being checked".into(),
                }),
            ),
            (
                "a panel",
                Some(Blocker::Panel {
                    name: "/mcp".into(),
                }),
            ),
        ] {
            assert!(!asks_unseen(&unseen, blocker.as_ref()), "{what}");
        }
        let nothing = Dialog {
            question: None,
            ..unseen
        };
        assert!(!asks_unseen(&nothing, Some(&choice(Some("Switch model?")))));
    }

    #[test]
    fn a_screen_dialog_is_another_once_the_screen_offers_other_options() {
        let opus = |labels: &[&str]| Blocker::Choice {
            question: Some("Select model".into()),
            options: labels
                .iter()
                .map(|label| DialogOption {
                    label: (*label).into(),
                    description: None,
                })
                .collect(),
            cursor: None,
            words: None,
        };
        let base = dialog(DialogAnswer::Pick, &["x"]);
        let base = Dialog {
            answer: None,
            asks: false,
            options: Vec::new(),
            ..base
        };
        let id = |read: &Blocker| filled(base.clone(), Some(read)).id;
        let shown = id(&opus(&["Opus", "Haiku"]));
        assert_eq!(id(&opus(&["Opus", "Haiku"])), shown);
        assert_ne!(id(&opus(&["Opus", "Sonnet"])), shown);
        let view = |text: &str| id(&Blocker::Unknown { text: text.into() });
        assert_eq!(view("Resume session"), view("Resume session\n1 match"));
        assert_ne!(view("Resume session"), shown);
    }

    fn dialog(answer: DialogAnswer, labels: &[&str]) -> Dialog {
        Dialog {
            id: "a".repeat(32),
            header: Some("elicit".into()),
            question: Some("Asks".into()),
            options: labels
                .iter()
                .map(|label| DialogOption {
                    label: (*label).into(),
                    description: None,
                })
                .collect(),
            answer: Some(answer),
            asks: false,
        }
    }

    /// A plan goes on in no looser a mode than the agent planned from, its context
    /// kept, and nothing else's dialog is taken for a plan's.
    #[test]
    fn a_plan_is_approved_by_the_option_of_the_mode_before_it_alone() {
        let shown = |question: &str, labels: &[&str]| Blocker::Choice {
            question: Some(question.into()),
            options: dialog(DialogAnswer::Pick, labels).options,
            cursor: Some(0),
            words: None,
        };
        let asked = "1. One\nWould you like to proceed?";
        let options = [
            "Yes, clear context and bypass permissions",
            "Yes, and switch to BYPASS PERMISSIONS (no further prompts) for this session",
            "Yes, manually approve edits",
            "Tell Claude what to change",
        ];
        let plan = shown(asked, &options);
        assert_eq!(plan_option(&plan, "bypassPermissions"), Some(2));
        for mode in ["default", "acceptEdits", "auto", "dontAsk", "unheard"] {
            assert_eq!(plan_option(&plan, mode), Some(3), "{mode}");
        }
        assert_eq!(
            plan_option(&shown(asked, &options[2..]), "bypassPermissions"),
            None
        );
        let mut writing = plan;
        if let Blocker::Choice { cursor, .. } = &mut writing {
            *cursor = Some(3);
        }
        assert_eq!(plan_option(&writing, "bypassPermissions"), None);
        let other = shown("Do you want to proceed?", &options);
        assert_eq!(plan_option(&other, "bypassPermissions"), None);
    }

    #[test]
    fn keys_go_only_to_the_dialog_the_screen_shows() {
        let mods = dialog(
            DialogAnswer::Pick,
            &["How does this work?", "Turn them on", "Not now"],
        );
        let screen = " ☐ Mods\n│ Turn on the mods Claude writes in this session?\n\
            ❯ 1. How does this work?\n  2. Turn them on\n  3. Not now\n     New and changed mods load.\n\
            ───\n  4. Chat about this\nEnter to select · ↑/↓ to navigate · Esc to cancel";
        assert!(on_screen(&mods, &DialogChoice::Option(2), screen));
        assert!(!on_screen(&mods, &DialogChoice::Option(3), screen));
        // Closed, or another dialog: the prompt would take the digit.
        assert!(!on_screen(
            &mods,
            &DialogChoice::Option(2),
            "❯ \n  ⏸ manual mode on"
        ));
        let other = dialog(
            DialogAnswer::Pick,
            &["Switch automatically", "Stay on Fable 5.2"],
        );
        assert!(!on_screen(&other, &DialogChoice::Option(0), screen));

        let form = dialog(DialogAnswer::Confirm, &["Accept", "Decline"]);
        let shown =
            "  MCP server “elicit” requests your input\n  Fixture asks\n  ❯ Accept    Decline";
        assert!(on_screen(&form, &DialogChoice::Option(1), shown));
        assert!(!on_screen(
            &form,
            &DialogChoice::Option(1),
            &shown.replace("elicit", "other")
        ));
        assert!(!on_screen(&form, &DialogChoice::Option(0), "❯ "));

        // A checkbox only as the Mod read it: one ticked in the terminal
        // meanwhile would be unticked by the keys.
        let check = dialog(
            DialogAnswer::Check { ticked: false },
            &["Accept", "Decline"],
        );
        let unticked = "  MCP server “elicit” requests your input\n  Asks\n\n  ❯ I checked it:  No\n\n    Accept    Decline\n\n  Esc to cancel · ↑/↓ to navigate · Backspace to unset · Space to toggle";
        assert!(on_screen(&check, &DialogChoice::Option(0), unticked));
        assert!(on_screen(
            &check,
            &DialogChoice::Option(0),
            &unticked.replace(":  No", ":  not set")
        ));
        assert!(!on_screen(
            &check,
            &DialogChoice::Option(0),
            &unticked.replace(":  No", ":  Yes")
        ));
        let ticked = dialog(DialogAnswer::Check { ticked: true }, &["Accept", "Decline"]);
        assert!(on_screen(
            &ticked,
            &DialogChoice::Option(0),
            &unticked.replace(":  No", ":  Yes")
        ));
        assert!(!on_screen(&ticked, &DialogChoice::Option(0), unticked));
    }

    #[test]
    fn keys_wait_until_the_dialog_stayed_drawn_past_its_opening_grace() {
        let slept = std::cell::Cell::new(Duration::ZERO);
        let sleep = |gap| slept.set(slept.get() + gap);
        let mut looks = vec![true, true].into_iter();
        assert!(drawn_past_grace(|| Ok(looks.next().unwrap()), sleep).unwrap());
        assert_eq!(slept.get(), OPENING_GRACE);
        // Closed meanwhile: nothing is typed.
        let mut looks = vec![true, false].into_iter();
        assert!(!drawn_past_grace(|| Ok(looks.next().unwrap()), sleep).unwrap());
        slept.set(Duration::ZERO);
        assert!(!drawn_past_grace(|| Ok(false), sleep).unwrap());
        assert_eq!(slept.get(), Duration::ZERO, "not drawn: refused at once");
    }

    fn agent() -> Agent {
        serde_json::from_value(serde_json::json!({
            "provider": "agy", "title": "", "pid": 1, "session_id": "", "state": "input",
            "question_pending": false, "detail": "", "updated_ms": 1, "source": "hook", "cwd": "/tmp"
        }))
        .unwrap()
    }

    /// Asked again once it had closed, the same question is a new one.
    #[test]
    fn what_stayed_open_is_forgotten_once_the_screen_is_without_it() {
        let agent = agent();
        let id = |c: &str| c.repeat(32);
        let stays = |open: Option<&str>, certain| {
            forget_closed(&agent, "1", open, certain);
            unclosed(&id("1"))
        };
        remember_unclosed(&agent, "1", &id("1"));
        remember_unclosed(&agent, "2", &id("2"));
        assert!(stays(Some(&id("1")), true), "still open");
        assert!(stays(None, false), "perhaps being drawn");
        assert!(stays(Some(&id("1")), false), "it was");
        assert!(stays(None, false));
        assert!(!stays(None, false), "gone twice in a row");
        remember_unclosed(&agent, "1", &id("1"));
        assert!(!stays(Some(&id("3")), true), "another in its place");
        assert!(unclosed(&id("2")), "of another process");
    }

    #[test]
    fn a_dialog_typed_into_once_that_stayed_open_is_the_terminals() {
        let mut open = dialog(DialogAnswer::Confirm, &["Accept", "Decline"]);
        open.id = "b".repeat(32);
        assert!(!answerable(&open.id, None), "no pane");
        let agent = agent();
        remember_unclosed(&agent, "1", &open.id);
        assert!(unclosed(&open.id));
        let failed =
            remember_unclosed_on_failure(&agent, "1", &"c".repeat(32), || anyhow::bail!("gone"));
        assert!(failed.is_err() && unclosed(&"c".repeat(32)));
        for i in 0..MAX_UNCLOSED {
            remember_unclosed(&agent, "1", &format!("{i:032}"));
        }
        assert!(!unclosed(&open.id), "only the newest are kept");
    }

    #[test]
    fn clear_prompt_rechecks_before_pressing_and_stops_when_clear_key_leaves() {
        use std::sync::{Arc, Mutex};
        struct RecordingInput(Arc<Mutex<Vec<String>>>);
        impl crate::terminals::terminal::Input for RecordingInput {
            fn submit(&self, _: &str) -> Result<()> {
                Ok(())
            }
            fn key(&self, key: KeyPress) -> Result<()> {
                self.0.lock().unwrap().push(key.key);
                Ok(())
            }
            fn paste(&self, _: &str) -> Result<()> {
                Ok(())
            }
        }

        // Survey disappears between initial read and post-pin re-read: no key typed.
        let keys = Arc::new(Mutex::new(Vec::new()));
        let screens = Mutex::new(vec!["prompt", "survey"]);
        assert!(!clear_prompt_with(
            || screens.lock().unwrap().pop().map(str::to_owned),
            |s| (s == "survey").then(|| "0".into()),
            || Some(Box::new(RecordingInput(keys.clone()))),
            || false,
            Duration::from_secs(6),
            Duration::from_millis(1),
        ));
        assert!(keys.lock().unwrap().is_empty());

        // After pressing, if survey closes (even if another blocker shows), wait ends at once.
        let keys = Arc::new(Mutex::new(Vec::new()));
        let screens = Mutex::new(vec!["other-blocker", "survey", "survey"]);
        let started = Instant::now();
        assert!(clear_prompt_with(
            || screens.lock().unwrap().pop().map(str::to_owned),
            |s| (s == "survey").then(|| "0".into()),
            || Some(Box::new(RecordingInput(keys.clone()))),
            || false,
            Duration::from_secs(6),
            Duration::from_millis(1),
        ));
        assert_eq!(*keys.lock().unwrap(), ["0"]);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn settled_undismissible_blocker_ignores_clearable_survey_without_typing() {
        // Survey (`clear_key` = Some) is treated as ready on read-only checks.
        let survey = blocker_ignoring_clearable(
            "survey",
            |_| {
                Ok(Some(Blocker::Panel {
                    name: "survey".into(),
                }))
            },
            |s| (s == "survey").then(|| "0".into()),
        );
        assert_eq!(survey.unwrap(), None);

        // A real permission prompt (`clear_key` = None) still blocks.
        let prompt = blocker_ignoring_clearable(
            "allow?",
            |_| {
                Ok(Some(Blocker::Panel {
                    name: "allow".into(),
                }))
            },
            |_| None,
        );
        assert_eq!(
            prompt.unwrap(),
            Some(Blocker::Panel {
                name: "allow".into()
            })
        );
    }

    #[test]
    fn answer_refuses_when_pane_typing_lock_is_held() {
        struct NeverHost;
        impl Terminal for NeverHost {
            fn socket(&self) -> &std::path::Path {
                std::path::Path::new("/tmp/t.sock")
            }
            fn server_key(&self) -> Result<String> {
                unreachable!()
            }
            fn panes(&self) -> Result<Vec<Pane>> {
                unreachable!()
            }
            fn sessions(&self) -> Result<(String, Vec<crate::terminals::terminal::Session>)> {
                unreachable!()
            }
            fn capture(&self, _: &Pane, _: u32) -> Result<String> {
                panic!("must not capture while pane typing lock is held")
            }
            fn screen(&self, _: &Pane) -> Result<crate::terminals::terminal::Screen> {
                unreachable!()
            }
            fn input_activity(&self, _: &str, _: &str, _: &Pane) -> Result<String> {
                unreachable!()
            }
            fn input_revisions(&self) -> String {
                unreachable!()
            }
            fn pin(&self, _: &Pane) -> Result<Box<dyn crate::terminals::terminal::Input>> {
                panic!("must not pin while pane typing lock is held")
            }
            fn launch_project(
                &self,
                _: &crate::terminals::terminal::LaunchDestination<'_>,
            ) -> Result<String> {
                unreachable!()
            }
            fn place(
                &self,
                _: &str,
                _: crate::terminals::terminal::LaunchDestination<'_>,
                _: &[&str],
            ) -> Result<crate::terminals::terminal::LaunchReceipt> {
                unreachable!()
            }
            fn master_receipt(
                &self,
                _: &crate::terminals::terminal::TerminalRef,
            ) -> Result<crate::agents::master_start::Receipt> {
                unreachable!()
            }
        }
        let agent = agent();
        let pane = Pane {
            server: "/tmp/t.sock,1,1,boot".into(),
            session: "$0".into(),
            session_name: "work".into(),
            managed_project: None,
            attached: false,
            activity: 0,
            window: "@0".into(),
            window_index: 0,
            window_name: "agy".into(),
            window_active: true,
            id: "%77".into(),
            index: 0,
            active: true,
            pid: 1,
            command: "agy".into(),
            title: "agy".into(),
            title_fixed: false,
            cwd: "/tmp".into(),
            dead: false,
            program: None,
            agents: Vec::new(),
        };
        let _lock = crate::agents::screen_input::lock_pane(&pane).unwrap();
        let outcome = answer(
            &agent,
            "1",
            Some(&pane),
            &NeverHost,
            &"d".repeat(32),
            &DialogChoice::Option(0),
        )
        .unwrap();
        assert_eq!(outcome, Outcome::Refused("not_on_screen"));
    }
}
