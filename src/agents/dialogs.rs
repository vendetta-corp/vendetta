//! The owner's answer to a dialog an agent's terminal shows that its bridge
//! did not raise (docs/dev/agents.md): typed into the agent's tmux pane as
//! keys, then seen closed by its Mod.
use crate::agents::discovery::Agent;
use crate::terminals::terminal::{KeyPress, Pane, Terminal};
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use vendetta_harness::native::{Dialog, DialogAnswer, DialogChoice, DialogKey};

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
fn in_tmux(pane: Option<&Pane>) -> bool {
    pane.is_some_and(|pane| {
        !pane.dead
            && vendetta_protocol::pane::server_kind(&pane.server)
                == Some(vendetta_protocol::pane::TMUX)
    })
}

/// The dialog as `read_agent_dialog` shows it: its answer left out where the
/// owner cannot give one from an app (no tmux pane, or typed once already).
pub(crate) fn shown(mut dialog: Dialog, pane: Option<&Pane>) -> Dialog {
    if !in_tmux(pane) || unclosed(&dialog.id) {
        dialog.answer = None;
    }
    dialog
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether `screen` shows `dialog` as Claude Code draws it, so the keys reach
/// it and nothing else: a confirmation's numbered option, or an MCP form.
fn on_screen(dialog: &Dialog, choice: &DialogChoice, screen: &str) -> bool {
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
            screen.contains("requests your input")
                && screen.contains(if ticked { "\u{2612}" } else { "\u{2610}" })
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
        crate::agents::interactive::read_dialog(agent, start)
            .ok()
            .flatten()
            .filter(|dialog| dialog.validate().is_ok())
    };
    let Some(dialog) = read().filter(|dialog| dialog.id == dialog_id) else {
        return Ok(Outcome::Refused("closed"));
    };
    if dialog.answer.is_none() || unclosed(&dialog.id) {
        return Ok(Outcome::Refused("terminal_only"));
    }
    let Ok(keys) = dialog.keys(choice) else {
        return Ok(Outcome::Refused("invalid_answer"));
    };
    let Some(pane) = pane.filter(|_| in_tmux(pane)) else {
        return Ok(Outcome::Refused("no_tmux"));
    };
    let shown = || {
        host.capture(pane, 0)
            .is_ok_and(|screen| on_screen(&dialog, choice, &screen))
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
            }
        }
        Ok(())
    })?;
    let deadline = Instant::now() + CLOSE_WAIT;
    loop {
        if read().is_none_or(|open| open.id != dialog.id) {
            return Ok(Outcome::Answered);
        }
        if Instant::now() >= deadline {
            remember_unclosed(&dialog.id);
            return Ok(Outcome::NotClosed);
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
        let unticked = "  MCP server “elicit” requests your input\n  Asks\n  ❯ ✔ I checked it: ☐\n    Accept    Decline";
        assert!(on_screen(&check, &DialogChoice::Option(0), unticked));
        assert!(!on_screen(
            &check,
            &DialogChoice::Option(0),
            &unticked.replace('☐', "☒")
        ));
        let ticked = dialog(DialogAnswer::Check { ticked: true }, &["Accept", "Decline"]);
        assert!(on_screen(
            &ticked,
            &DialogChoice::Option(0),
            &unticked.replace('☐', "☒")
        ));
        assert!(!on_screen(&ticked, &DialogChoice::Option(0), unticked));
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
        assert!(shown(open.clone(), None).answer.is_none(), "no tmux pane");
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
