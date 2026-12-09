//! The owner's answer to a dialog an agent's terminal shows that its bridge
//! did not raise (docs/dev/agents.md): typed into the agent's tmux pane as
//! keys, then seen closed by its Mod. One its Mod could not describe is read
//! off the screen (`Blocker`): its numbered options, Esc, or leaving it.
use crate::agents::discovery::Agent;
use crate::terminals::terminal::{KeyPress, Pane, Terminal};
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use vendetta_harness::native::{Blocker, Dialog, DialogAnswer, DialogChoice, DialogKey};

/// How long a dialog may take to close once its answer is typed: its Mod
/// looks every half second and closes it after two looks without it.
const CLOSE_WAIT: Duration = Duration::from_secs(6);
/// Between keys, so the terminal reads each as one; after Enter, long enough
/// for Claude's form to move to its next row (60 ms lost the second Enter).
const KEY_GAP: Duration = Duration::from_millis(60);
const ENTER_GAP: Duration = Duration::from_millis(400);
/// How long a dialog stays drawn before its keys are typed: Claude refuses
/// keys for 150 ms after it paints a dialog, and each refused key restarts that.
const OPENING_GRACE: Duration = Duration::from_millis(300);
/// Dialogs that stayed open after an answer was typed, never typed into again.
const MAX_UNCLOSED: usize = 32;
static UNCLOSED: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// What came of the owner's answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Typed, and the dialog closed.
    Answered,
    /// Nothing was typed, for this reason.
    Refused(&'static str),
    /// Typed, and the dialog is still open: it is the terminal's from now on.
    NotClosed,
    /// The owner left it open: nothing typed.
    Left,
}

fn unclosed(id: &str) -> bool {
    UNCLOSED.lock().unwrap().iter().any(|known| known == id)
}

fn remember_unclosed(id: &str) {
    let mut known = UNCLOSED.lock().unwrap();
    known.push_back(id.to_owned());
    while known.len() > MAX_UNCLOSED {
        known.pop_front();
    }
}

/// Whether `pane` is a live tmux pane: keys are typed there alone, never into
/// another host's terminal or an agent outside every host.
pub(crate) fn in_tmux(pane: Option<&Pane>) -> bool {
    pane.is_some_and(|pane| {
        !pane.dead
            && vendetta_protocol::pane::server_kind(&pane.server)
                == Some(vendetta_protocol::pane::TMUX)
    })
}

/// What holds the agent's terminal, read off `screen` by its harness.
pub(crate) fn blocker(provider: &str, screen: &str) -> Option<Blocker> {
    crate::agents::harness_link::link(provider)
        .ok()?
        .get()
        .blocker(screen)
        .ok()
        .flatten()
}

/// What holds the agent's tmux pane now, read off its screen.
pub(crate) fn pane_blocker(
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Option<Blocker> {
    let pane = pane.filter(|_| in_tmux(pane))?;
    let screen = host.capture(pane, 0).ok()?;
    blocker(agent.provider.as_str(), &screen)
}

/// Whether the agent's harness has a Mod that tells of its dialogs; one
/// without is read off its screen alone (Codex).
fn bridged(agent: &Agent) -> bool {
    crate::agents::harness::capabilities(agent.provider.as_str()).has_mod
}

/// The dialog open in the agent's terminal, as its bridge tells it, or, for
/// a harness with none, as its screen shows one: unfilled.
pub(crate) fn open_dialog(
    agent: &Agent,
    start: &str,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<Option<Dialog>> {
    if bridged(agent) {
        return crate::agents::interactive::read_dialog(agent, start);
    }
    if agent.question_pending || pane_blocker(agent, pane, host).is_none() {
        return Ok(None);
    }
    let base = Dialog {
        id: format!("{}:{}:{}", agent.pid, start, agent.session_id),
        header: None,
        question: None,
        options: Vec::new(),
        answer: None,
    };
    Ok(Some(Dialog {
        id: screen_id(&base),
        ..base
    }))
}

/// Whether the owner can answer the dialog `id` from an app: shown in a
/// tmux pane, and never typed into already.
fn answerable(id: &str, pane: Option<&Pane>) -> bool {
    in_tmux(pane) && !unclosed(id)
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

/// The dialog as `read_agent_dialog` shows it, filled in from the screen
/// where its bridge could not describe it; its answer left out where the
/// owner cannot give one from an app (no tmux pane, or typed once already).
pub(crate) fn shown(
    dialog: Dialog,
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Dialog {
    let blocker = if dialog.answer.is_none() && in_tmux(pane) {
        pane_blocker(agent, pane, host)
    } else {
        None
    };
    let mut dialog = filled(dialog, blocker.as_ref());
    if !answerable(&dialog.id, pane) || dialog.validate().is_err() {
        dialog.answer = None;
    }
    dialog
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether `screen` shows `dialog` as Claude Code draws it, so the keys reach
/// it and nothing else: a confirmation's numbered option, or an MCP form.
fn on_screen(dialog: &Dialog, choice: &DialogChoice, screen: &str, read: Option<&Blocker>) -> bool {
    if let Some(DialogAnswer::Screen { .. }) = dialog.answer {
        // The screen offers what the owner saw: the same numbered options,
        // or none, a view whose text may have moved on.
        return read.is_some_and(|read| {
            let now = read.fill(Dialog {
                answer: None,
                ..dialog.clone()
            });
            now.options == dialog.options
        }) && matches!(choice, DialogChoice::Option(index) if *index < dialog.options.len());
    }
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
/// its tmux pane, once, and waits for its Mod to see it closed. Refused,
/// typing nothing, unless that dialog is still open, takes that answer, and
/// shows on the pane's screen.
pub(crate) fn answer(
    agent: &Agent,
    start: &str,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    dialog_id: &str,
    choice: &DialogChoice,
) -> Result<Outcome> {
    let read = || {
        open_dialog(agent, start, pane, host)
            .ok()
            .flatten()
            .filter(|dialog| dialog.validate().is_ok())
    };
    let screen_blocker = || {
        pane.filter(|_| in_tmux(pane))
            .and_then(|pane| host.capture(pane, 0).ok())
            .map(|screen| {
                let read = blocker(agent.provider.as_str(), &screen);
                (screen, read)
            })
    };
    // The dialog open now, filled in from the screen as the owner saw it.
    let current = || {
        read().map(|dialog| {
            let read = if dialog.answer.is_none() {
                screen_blocker().and_then(|(_, read)| read)
            } else {
                None
            };
            filled(dialog, read.as_ref())
        })
    };
    let Some(dialog) = current().filter(|dialog| dialog.id == dialog_id) else {
        return Ok(Outcome::Refused("closed"));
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
    let Some(pane) = pane.filter(|_| in_tmux(pane)) else {
        return Ok(Outcome::Refused("no_tmux"));
    };
    let shown = || {
        screen_blocker()
            .is_some_and(|(screen, read)| on_screen(&dialog, choice, &screen, read.as_ref()))
    };
    if !drawn_past_grace(shown, std::thread::sleep) {
        return Ok(Outcome::Refused("not_on_screen"));
    }
    let input = host.pin(pane)?;
    // Once a key is typed the answer is given: any failure after it is the
    // terminal's to settle, never typed again.
    remember_unclosed_on_failure(&dialog.id, || {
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
                DialogKey::Escape => input.key(press("escape"))?,
            }
        }
        Ok(())
    })?;
    let deadline = Instant::now() + CLOSE_WAIT;
    loop {
        if current().is_none_or(|open| open.id != dialog.id) {
            return Ok(Outcome::Answered);
        }
        if Instant::now() >= deadline {
            remember_unclosed(&dialog.id);
            return Ok(Outcome::NotClosed);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Closes the read-only panel holding the agent's tmux pane (`/mcp`,
/// settings) with Esc, for the owner's message that arrives meanwhile: only
/// once its screen has shown that panel past Claude's opening grace, and only
/// a panel, never a dialog that asks. Its name once its Mod sees the keys
/// free; `None` when nothing was typed or the panel stayed.
pub(crate) fn close_panel(
    agent: &Agent,
    start: &str,
    pane: Option<&Pane>,
    host: &dyn Terminal,
) -> Result<Option<String>> {
    let Some(pane) = pane.filter(|_| in_tmux(pane)) else {
        return Ok(None);
    };
    let panel = || match pane_blocker(agent, Some(pane), host) {
        Some(Blocker::Panel { name }) => Some(name),
        _ => None,
    };
    let Some(name) = panel() else {
        return Ok(None);
    };
    if !drawn_past_grace(|| panel().as_ref() == Some(&name), std::thread::sleep) {
        return Ok(None);
    }
    host.pin(pane)?.key(press("escape"))?;
    let deadline = Instant::now() + CLOSE_WAIT;
    loop {
        let open = open_dialog(agent, start, Some(pane), host)
            .ok()
            .flatten()
            .is_some();
        if !open && panel().is_none() {
            return Ok(Some(name));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Whether the dialog is drawn, and still is once Claude's opening grace has
/// passed since it was first seen, so the keys typed next are taken.
fn drawn_past_grace(mut shown: impl FnMut() -> bool, sleep: impl Fn(Duration)) -> bool {
    if !shown() {
        return false;
    }
    sleep(OPENING_GRACE);
    shown()
}

fn remember_unclosed_on_failure(id: &str, typing: impl FnOnce() -> Result<()>) -> Result<()> {
    let typed = typing();
    if typed.is_err() {
        remember_unclosed(id);
    }
    typed
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_harness::native::DialogOption;

    fn plain_on_screen(dialog: &Dialog, choice: &DialogChoice, screen: &str) -> bool {
        on_screen(dialog, choice, screen, None)
    }

    #[test]
    fn a_screen_dialog_is_answered_only_while_the_screen_offers_the_same() {
        let opus = |labels: &[&str]| Blocker::Choice {
            question: Some("Select model".into()),
            options: labels
                .iter()
                .map(|label| DialogOption {
                    label: (*label).into(),
                    description: None,
                })
                .collect(),
        };
        let base = dialog(DialogAnswer::Pick, &["x"]);
        let base = Dialog {
            answer: None,
            options: Vec::new(),
            ..base
        };
        let shown = opus(&["Opus", "Haiku"]).fill(base.clone());
        let pick = DialogChoice::Option(1);
        assert!(on_screen(
            &shown,
            &pick,
            "",
            Some(&opus(&["Opus", "Haiku"]))
        ));
        assert!(!on_screen(
            &shown,
            &pick,
            "",
            Some(&opus(&["Opus", "Sonnet"]))
        ));
        assert!(
            !on_screen(&shown, &pick, "", None),
            "the prompt shows again"
        );
        let view = Blocker::Unknown {
            text: "Resume session".into(),
        }
        .fill(base);
        let moved = Blocker::Unknown {
            text: "Resume session\n1 match".into(),
        };
        assert!(on_screen(&view, &DialogChoice::Option(0), "", Some(&moved)));
        assert!(!on_screen(
            &view,
            &DialogChoice::Option(0),
            "",
            Some(&opus(&["Opus", "Haiku"]))
        ));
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
        }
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
        assert!(plain_on_screen(&mods, &DialogChoice::Option(2), screen));
        assert!(!plain_on_screen(&mods, &DialogChoice::Option(3), screen));
        // Closed, or another dialog: the prompt would take the digit.
        assert!(!plain_on_screen(
            &mods,
            &DialogChoice::Option(2),
            "❯ \n  ⏸ manual mode on"
        ));
        let other = dialog(
            DialogAnswer::Pick,
            &["Switch automatically", "Stay on Fable 5.2"],
        );
        assert!(!plain_on_screen(&other, &DialogChoice::Option(0), screen));

        let form = dialog(DialogAnswer::Confirm, &["Accept", "Decline"]);
        let shown =
            "  MCP server “elicit” requests your input\n  Fixture asks\n  ❯ Accept    Decline";
        assert!(plain_on_screen(&form, &DialogChoice::Option(1), shown));
        assert!(!plain_on_screen(
            &form,
            &DialogChoice::Option(1),
            &shown.replace("elicit", "other")
        ));
        assert!(!plain_on_screen(&form, &DialogChoice::Option(0), "❯ "));

        // A checkbox only as the Mod read it: one ticked in the terminal
        // meanwhile would be unticked by the keys.
        let check = dialog(
            DialogAnswer::Check { ticked: false },
            &["Accept", "Decline"],
        );
        let unticked = "  MCP server “elicit” requests your input\n  Asks\n\n  ❯ I checked it:  No\n\n    Accept    Decline\n\n  Esc to cancel · ↑/↓ to navigate · Backspace to unset · Space to toggle";
        assert!(plain_on_screen(&check, &DialogChoice::Option(0), unticked));
        assert!(plain_on_screen(
            &check,
            &DialogChoice::Option(0),
            &unticked.replace(":  No", ":  not set")
        ));
        assert!(!plain_on_screen(
            &check,
            &DialogChoice::Option(0),
            &unticked.replace(":  No", ":  Yes")
        ));
        let ticked = dialog(DialogAnswer::Check { ticked: true }, &["Accept", "Decline"]);
        assert!(plain_on_screen(
            &ticked,
            &DialogChoice::Option(0),
            &unticked.replace(":  No", ":  Yes")
        ));
        assert!(!plain_on_screen(
            &ticked,
            &DialogChoice::Option(0),
            unticked
        ));
    }

    #[test]
    fn keys_wait_until_the_dialog_stayed_drawn_past_its_opening_grace() {
        let slept = std::cell::Cell::new(Duration::ZERO);
        let sleep = |gap| slept.set(slept.get() + gap);
        let mut looks = vec![true, true].into_iter();
        assert!(drawn_past_grace(|| looks.next().unwrap(), sleep));
        assert_eq!(slept.get(), OPENING_GRACE);
        // Closed meanwhile: nothing is typed.
        let mut looks = vec![true, false].into_iter();
        assert!(!drawn_past_grace(|| looks.next().unwrap(), sleep));
        slept.set(Duration::ZERO);
        assert!(!drawn_past_grace(|| false, sleep));
        assert_eq!(slept.get(), Duration::ZERO, "not drawn: refused at once");
    }

    #[test]
    fn a_dialog_typed_into_once_that_stayed_open_is_the_terminals() {
        let mut open = dialog(DialogAnswer::Confirm, &["Accept", "Decline"]);
        open.id = "b".repeat(32);
        assert!(!answerable(&open.id, None), "no tmux pane");
        remember_unclosed(&open.id);
        assert!(unclosed(&open.id));
        let failed = remember_unclosed_on_failure(&"c".repeat(32), || anyhow::bail!("gone"));
        assert!(failed.is_err() && unclosed(&"c".repeat(32)));
        for i in 0..MAX_UNCLOSED {
            remember_unclosed(&format!("{i:032}"));
        }
        assert!(!unclosed(&open.id), "only the newest are kept");
    }
}
