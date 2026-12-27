//! The owner's own message to an agent stopped with Escape in its terminal,
//! entered there as if they had typed it.
use super::discovery::Agent;
use super::message_log::Sending;
use super::screen_input::{self, TypingLock};
use super::{dialogs, interactive};
use crate::terminals::terminal::{KeyPress, Pane, Terminal};
use anyhow::Result;
use std::cell::RefCell;
use std::time::{Duration, Instant};
use vendetta_harness::native::Delivery;
use vendetta_protocol::InputBlockReason;

/// How long the message may take to show in the prompt, and the harness to say
/// it has it once Enter went. `VENDETTA_TEST_ESCAPED_MS` in a test.
const WAIT: Duration = Duration::from_secs(3);
const LOOKS: Duration = Duration::from_millis(100);

/// The Mod of the agent, as this asks it.
trait Prompt {
    /// Puts `text` alone in the prompt, answering the id it goes by; `Busy`
    /// while someone types there.
    fn put(&self, text: &str) -> Result<String>;
    /// Whether it stands there alone, nothing typed beside it.
    fn alone(&self, id: &str) -> Result<bool>;
    /// Takes it back out, unless it was entered.
    fn take_back(&self, id: &str) -> Result<()>;
    fn fate(&self, id: &str) -> Option<Delivery>;
}

struct Mod<'a> {
    agent: &'a Agent,
    start: &'a str,
    message: RefCell<&'a mut Sending>,
}

impl Prompt for Mod<'_> {
    fn put(&self, text: &str) -> Result<String> {
        interactive::type_text(self.agent, self.start, text, &mut self.message.borrow_mut())
    }
    fn alone(&self, id: &str) -> Result<bool> {
        interactive::typed_alone(self.agent, self.start, id)
    }
    fn take_back(&self, id: &str) -> Result<()> {
        interactive::withdraw(self.agent, self.start, id)?;
        self.message.borrow_mut().refused();
        Ok(())
    }
    fn fate(&self, id: &str) -> Option<Delivery> {
        interactive::told(self.agent, self.start)
            .ok()?
            .fates
            .into_iter()
            .find_map(|(fate, state)| (fate == id).then_some(state))
    }
}

/// Enters `text`, the owner's alone (the caller's to know), at the prompt of
/// `agent`: its Mod puts it there, and Enter is pressed once the screen shows
/// the prompt with text in it and nothing over it, and the Mod says it is that
/// message alone: `Busy` while someone types beside it. Answers its command id and
/// fate, `Waiting` while that is not known; an error sent nothing, and the
/// prompt is as it was.
pub fn enter(
    agent: &Agent,
    start: &str,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    typing_lock: &mut Option<TypingLock>,
    text: &str,
    message: &mut Sending,
) -> std::result::Result<(String, Delivery), InputBlockReason> {
    let prompt = Mod {
        agent,
        start,
        message: RefCell::new(message),
    };
    enter_with(&prompt, agent, pane, host, typing_lock, text)
}

fn enter_with(
    prompt: &dyn Prompt,
    agent: &Agent,
    pane: Option<&Pane>,
    host: &dyn Terminal,
    typing_lock: &mut Option<TypingLock>,
    text: &str,
) -> std::result::Result<(String, Delivery), InputBlockReason> {
    const STOPPED: InputBlockReason = InputBlockReason::Stopped;
    let pane = dialogs::live(pane).ok_or(STOPPED)?;
    screen_input::ensure_pane_lock(typing_lock, pane).map_err(|_| InputBlockReason::Busy)?;
    let free = || matches!(dialogs::pane_blocker(agent, Some(pane), host), Ok(None));
    if !free() {
        return Err(STOPPED);
    }
    let input = host.pin(pane).map_err(|_| STOPPED)?;
    let id = prompt
        .put(text)
        .map_err(|error| match error.downcast_ref::<InputBlockReason>() {
            Some(InputBlockReason::Busy) => InputBlockReason::Busy,
            _ => STOPPED,
        })?;
    let limit = vendetta_protocol::deadline("ESCAPED", WAIT);
    // Its shell line, or another view, is no prompt to press Enter at.
    let shown = within(limit, || stands(agent, pane, host).then_some(())).is_some() && free();
    // Asked last, right before the key.
    let alone = if shown { prompt.alone(&id).ok() } else { None };
    let busy = alone == Some(false) || typing_lock.as_ref().is_some_and(TypingLock::preempted);
    let unknown = alone == Some(true) && !busy && {
        let _typing = typing_lock.as_ref().map(TypingLock::typing);
        let pressed = input.key(KeyPress {
            key: "enter".into(),
            ctrl: false,
            alt: false,
            shift: false,
        });
        if let Some(fate) = within(limit, || prompt.fate(&id)) {
            return Ok((id, fate));
        }
        // A key that failed may still reach the terminal.
        pressed.is_err()
    };
    if !unknown && prompt.take_back(&id).is_ok() {
        return Err(if busy {
            InputBlockReason::Busy
        } else {
            STOPPED
        });
    }
    Ok((id, Delivery::Waiting))
}

fn stands(agent: &Agent, pane: &Pane, host: &dyn Terminal) -> bool {
    let read = || -> Result<Option<bool>> {
        let screen = host.screen(pane)?.text;
        super::harness_link::link(agent.provider.as_str())?
            .get()
            .composer(&screen)
    };
    matches!(read(), Ok(Some(true)))
}

fn within<T>(limit: Duration, mut look: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + limit;
    loop {
        if let Some(found) = look() {
            return Some(found);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(LOOKS);
    }
}

#[cfg(test)]
mod tests {
    use super::super::any_terminal_tests::{Stub, shown_in};
    use super::*;
    use std::sync::Mutex;

    /// A Mod that says `fate` once Enter went, and gives back what was not entered.
    struct Fake<'a> {
        host: &'a Stub,
        fate: Option<Delivery>,
        entered: bool,
        alone: Option<bool>,
        refuses: Option<InputBlockReason>,
        calls: Mutex<Vec<String>>,
    }

    impl Prompt for Fake<'_> {
        fn put(&self, text: &str) -> Result<String> {
            self.calls.lock().unwrap().push(format!("put {text}"));
            match self.refuses {
                Some(why) => Err(why.into()),
                None => Ok("id".into()),
            }
        }
        fn alone(&self, _: &str) -> Result<bool> {
            self.alone.ok_or_else(|| anyhow::anyhow!("unknown"))
        }
        fn take_back(&self, _: &str) -> Result<()> {
            self.calls.lock().unwrap().push("back".into());
            anyhow::ensure!(!self.entered, "entered");
            Ok(())
        }
        fn fate(&self, _: &str) -> Option<Delivery> {
            self.fate.filter(|_| !self.host.typed().is_empty())
        }
    }

    #[test]
    fn a_message_is_entered_only_at_a_prompt_that_shows_it_and_is_never_left_there() {
        let instance = vendetta_instance::Instance::new("after-escape");
        instance.set_var("VENDETTA_TEST_ESCAPED_MS", "150");
        let _entered = instance.enter();
        const BOX: &str = "❯ hello\n";
        const STOPPED: InputBlockReason = InputBlockReason::Stopped;
        let id = "id".to_owned();
        let read = Some(Delivery::Read);
        for (what, screen, fate, entered, sent, typed, calls) in [
            (
                "taken",
                BOX,
                read,
                true,
                Ok((id.clone(), Delivery::Read)),
                1,
                "put hello",
            ),
            (
                "not taken",
                BOX,
                None,
                false,
                Err(STOPPED),
                1,
                "put hello, back",
            ),
            // Whether it runs is not known: told as waiting, never sent again.
            (
                "untold",
                BOX,
                None,
                true,
                Ok((id, Delivery::Waiting)),
                1,
                "put hello, back",
            ),
            (
                "a shell line",
                "! hello\n",
                read,
                false,
                Err(STOPPED),
                0,
                "put hello, back",
            ),
            (
                "empty",
                "❯ \n",
                read,
                false,
                Err(STOPPED),
                0,
                "put hello, back",
            ),
            (
                "a dialog",
                "Trust?\n1. Yes\n2. No\n",
                read,
                false,
                Err(STOPPED),
                0,
                "",
            ),
        ] {
            let host = Stub::new(Some(screen));
            let pane = shown_in(&format!("escaped {what}"), "idle");
            let prompt = Fake {
                host: &host,
                fate,
                entered,
                alone: Some(true),
                refuses: None,
                calls: Mutex::default(),
            };
            let agent = &pane.agents[0];
            let got = enter_with(&prompt, agent, Some(&pane), &host, &mut None, "hello");
            assert_eq!(got, sent, "{what}");
            assert_eq!(host.typed(), vec!["enter"; typed], "{what}");
            assert_eq!(prompt.calls.lock().unwrap().join(", "), calls, "{what}");
        }
        // The owner typing beside it is waited for; what the Mod cannot tell is not entered.
        for (alone, entered, answer) in [
            (Some(false), false, Err(InputBlockReason::Busy)),
            (Some(false), true, Ok(("id".to_owned(), Delivery::Waiting))),
            (None, false, Err(STOPPED)),
        ] {
            let host = Stub::new(Some(BOX));
            let pane = shown_in(&format!("escaped beside {alone:?} {entered}"), "idle");
            let prompt = Fake {
                host: &host,
                fate: read,
                entered,
                alone,
                refuses: None,
                calls: Mutex::default(),
            };
            let agent = &pane.agents[0];
            let got = enter_with(&prompt, agent, Some(&pane), &host, &mut None, "hello");
            assert_eq!(got, answer, "{alone:?} {entered}");
            assert!(host.typed().is_empty(), "{alone:?} {entered}");
            assert_eq!(prompt.calls.lock().unwrap().join(", "), "put hello, back");
        }
        // Refused by the Mod, the prompt was never touched.
        for (why, answer) in [
            (InputBlockReason::Busy, InputBlockReason::Busy),
            (InputBlockReason::TerminalPrompt, STOPPED),
        ] {
            let host = Stub::new(Some(BOX));
            let pane = shown_in(&format!("escaped refused {why:?}"), "idle");
            let prompt = Fake {
                host: &host,
                fate: read,
                entered: false,
                alone: Some(true),
                refuses: Some(why),
                calls: Mutex::default(),
            };
            let agent = &pane.agents[0];
            let got = enter_with(&prompt, agent, Some(&pane), &host, &mut None, "hello");
            assert_eq!(got, Err(answer));
            assert!(host.typed().is_empty());
            assert_eq!(prompt.calls.lock().unwrap().join(", "), "put hello");
        }
        let host = Stub::new(Some(BOX));
        let prompt = Fake {
            host: &host,
            fate: read,
            entered: true,
            alone: Some(true),
            refuses: None,
            calls: Mutex::default(),
        };
        let agent = &shown_in("escaped nowhere", "idle").agents[0];
        let got = enter_with(&prompt, agent, None, &host, &mut None, "hello");
        assert_eq!(got, Err(STOPPED), "no terminal to type in");
        assert!(prompt.calls.lock().unwrap().is_empty());
    }
}
