//! What reads an agent's screen and types into it does so in any terminal:
//! here one that is not tmux, which can also fail to be read.
use super::discovery::Agent;
use super::{dialogs, screen_input, screen_prompts};
use crate::terminals::terminal::{
    Input, KeyPress, LaunchDestination, LaunchReceipt, Pane, Screen, Session, Terminal, TerminalRef,
};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use vendetta_harness::native::{Blocker, Dialog, DialogChoice, Typed};
use vendetta_protocol::{InputBlockReason, State};

const DIALOG: &str = "Trust this folder?\n1. Yes\n2. No\n";
const PROMPT: &str = "ready\n";

/// A terminal of one pane showing `screen`, `None` when it cannot be read; a
/// key makes it show `then`: its prompt, as when the key closed its dialog.
#[derive(Clone)]
struct Stub(Arc<Mutex<Shown>>);

struct Shown {
    screen: Option<&'static str>,
    then: Option<&'static str>,
    captures: usize,
    typed: Vec<String>,
    /// A key's answer is lost on its way.
    cut_off: bool,
}

impl Stub {
    fn new(screen: Option<&'static str>) -> Self {
        Self(Arc::new(Mutex::new(Shown {
            screen,
            then: Some(PROMPT),
            captures: 0,
            typed: Vec::new(),
            cut_off: false,
        })))
    }
    fn then(self, then: Option<&'static str>) -> Self {
        self.0.lock().unwrap().then = then;
        self
    }
    fn typed(&self) -> Vec<String> {
        self.0.lock().unwrap().typed.clone()
    }
    fn captures(&self) -> usize {
        self.0.lock().unwrap().captures
    }
}

impl Input for Stub {
    fn submit(&self, text: &str) -> Result<()> {
        self.0.lock().unwrap().typed.push(text.into());
        Ok(())
    }
    fn key(&self, key: KeyPress) -> Result<()> {
        let mut shown = self.0.lock().unwrap();
        shown.typed.push(key.key);
        shown.screen = shown.then;
        if shown.cut_off {
            return Err(vendetta_protocol::Uncertain("the terminal went away".into()).into());
        }
        Ok(())
    }
    fn paste(&self, _: &str) -> Result<()> {
        unreachable!()
    }
}

impl Terminal for Stub {
    fn socket(&self) -> &Path {
        Path::new("/nonexistent")
    }
    fn server_key(&self) -> Result<String> {
        unreachable!()
    }
    fn panes(&self) -> Result<Vec<Pane>> {
        unreachable!()
    }
    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        unreachable!()
    }
    fn capture(&self, _: &Pane, lines: u32) -> Result<String> {
        assert_eq!(lines, 0, "the screen alone");
        let mut shown = self.0.lock().unwrap();
        shown.captures += 1;
        shown.screen.map(str::to_owned).context("cannot be read")
    }
    fn screen(&self, pane: &Pane) -> Result<Screen> {
        Ok(Screen {
            text: self.capture(pane, 0)?,
            width: 80,
            height: 24,
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: true,
        })
    }
    fn input_activity(&self, _: &str, _: &str, _: &Pane) -> Result<String> {
        unreachable!()
    }
    fn input_revisions(&self) -> String {
        unreachable!()
    }
    fn pin(&self, _: &Pane) -> Result<Box<dyn Input>> {
        Ok(Box::new(self.clone()))
    }
    fn launch_project(&self, _: &LaunchDestination<'_>) -> Result<String> {
        unreachable!()
    }
    fn place(&self, _: &str, _: LaunchDestination<'_>, _: &[&str]) -> Result<LaunchReceipt> {
        unreachable!()
    }
    fn master_receipt(&self, _: &TerminalRef) -> Result<super::master_start::Receipt> {
        unreachable!()
    }
}

/// An agent of the harness that reads its screen, in pane `id` of a terminal
/// that is not tmux.
fn shown_in(id: &str, state: &str) -> Pane {
    vendetta_layers_testing::serve();
    let agent: Agent = serde_json::from_value(serde_json::json!({
        "provider": vendetta_layers_testing::SCREENED, "title": "", "pid": 1, "session_id": "",
        "state": state, "question_pending": false, "detail": "", "updated_ms": 1,
        "source": "hook", "cwd": "/w",
    }))
    .unwrap();
    let mut pane = crate::terminals::terminal::tests::panes().remove(0);
    pane.server = "standin:/tmp/s,1,1,boot".into();
    pane.id = id.into();
    pane.agents = vec![agent];
    pane
}

#[test]
fn a_dialog_holds_typed_input_and_an_unread_screen_is_no_clear_one() {
    let pane = shown_in("held", "idle");
    let agent = &pane.agents[0];
    for check in [
        dialogs::settled_blocker,
        dialogs::settled_undismissible_blocker,
    ] {
        let held = check(agent, Some(&pane), &Stub::new(Some(DIALOG))).unwrap();
        assert!(matches!(held, Some(Blocker::Choice { .. })), "{held:?}");
        let clear = check(agent, Some(&pane), &Stub::new(Some(PROMPT))).unwrap();
        assert_eq!(clear, None);
        let unread = check(agent, Some(&pane), &Stub::new(None)).unwrap_err();
        assert_eq!(
            InputBlockReason::from_error(unread),
            InputBlockReason::ScreenUnread
        );
    }
}

#[test]
fn the_owner_answers_the_dialog_the_screen_shows() {
    let pane = shown_in("answered", "idle");
    let agent = &pane.agents[0];
    let host = Stub::new(Some(DIALOG));
    let shown = asked(agent, "1", &pane, &host);
    assert!(shown.answer.is_some(), "{shown:?}");
    let pick = DialogChoice::Option(1);
    let outcome = dialogs::answer(agent, "1", Some(&pane), &host, &shown.id, &pick).unwrap();
    assert_eq!(outcome, dialogs::Outcome::Answered);
    assert_eq!(host.typed(), ["2"]);
    assert_eq!(
        dialogs::open_dialog(agent, "1", Some(&pane), &host).unwrap(),
        None
    );
}

fn asked(agent: &Agent, start: &str, pane: &Pane, host: &Stub) -> Dialog {
    let (open, unread) = dialogs::shown(agent, start, Some(pane), host).unwrap();
    assert!(!unread);
    open.expect("a dialog")
}

#[test]
fn an_unread_screen_is_neither_no_dialog_nor_a_closed_one() {
    let instance = vendetta_instance::Instance::new("unread");
    instance.set_var("VENDETTA_TEST_DIALOG_CLOSE_MS", "150");
    let _entered = instance.enter();
    let mut pane = shown_in("unknown", "idle");
    let unread = Stub::new(None);
    assert_eq!(
        dialogs::shown(&pane.agents[0], "1", Some(&pane), &unread).unwrap(),
        (None, true)
    );
    let pick = DialogChoice::Option(0);
    let give = |pane: &Pane, start: &str, id: &str, host: &Stub| {
        dialogs::answer(&pane.agents[0], start, Some(pane), host, id, &pick).unwrap()
    };
    // Unread before the answer: nothing typed, and not told as closed.
    assert_eq!(
        give(&pane, "1", "x", &unread),
        dialogs::Outcome::Refused("screen_unread")
    );
    assert!(unread.typed().is_empty());
    // Unread after it: only a process that ended took its dialog with it.
    let pid = std::process::id();
    pane.agents[0].pid = pid;
    let running = super::discovery::process_start(pid);
    for (start, outcome) in [
        (running.as_str(), dialogs::Outcome::NotClosed),
        ("1", dialogs::Outcome::Answered),
    ] {
        let host = Stub::new(Some(DIALOG)).then(None);
        let shown = asked(&pane.agents[0], start, &pane, &host);
        assert_eq!(give(&pane, start, &shown.id, &host), outcome);
        assert_eq!(host.typed(), ["1"]);
    }
}

#[test]
fn a_panel_is_closed_only_once_a_reading_shows_it_gone() {
    let instance = vendetta_instance::Instance::new("panel");
    instance.set_var("VENDETTA_TEST_DIALOG_CLOSE_MS", "150");
    let _entered = instance.enter();
    let pane = shown_in("panel", "idle");
    for (then, closed) in [(Some(PROMPT), Some("/mcp".to_owned())), (None, None)] {
        let host = Stub::new(Some("panel /mcp\n")).then(then);
        let name = dialogs::close_panel(&pane.agents[0], "1", Some(&pane), &host, None).unwrap();
        assert_eq!(name, closed);
        assert_eq!(host.typed(), ["escape"]);
    }
    // Its Esc cut off: the message it held back stays refused, not uncertain.
    let host = Stub::new(Some("panel /mcp\n"));
    host.0.lock().unwrap().cut_off = true;
    let name = dialogs::close_panel(&pane.agents[0], "1", Some(&pane), &host, None).unwrap();
    assert_eq!(name, None);
    assert_eq!(host.typed(), ["escape"]);
}

#[test]
fn a_harness_that_cannot_be_asked_is_told_apart_from_an_unread_screen() {
    let mut pane = shown_in("harnessless", "idle");
    pane.agents[0].provider = "nobody".parse().unwrap();
    let host = Stub::new(Some(PROMPT));
    let unknown = dialogs::settled_blocker(&pane.agents[0], Some(&pane), &host).unwrap_err();
    assert_eq!(
        InputBlockReason::from_error(unknown),
        InputBlockReason::HarnessUnavailable
    );
}

#[test]
fn what_a_prompt_holds_is_an_error_when_it_cannot_be_told() {
    let mut pane = shown_in("prompt", "idle");
    let holds = |pane: Option<&Pane>, agent: &Agent, screen| {
        let held = screen_input::holds(agent, pane, &Stub::new(screen), "/ps");
        held.map_err(InputBlockReason::from_error)
    };
    let agent = pane.agents[0].clone();
    assert_eq!(holds(Some(&pane), &agent, Some(PROMPT)), Ok(None));
    assert_eq!(
        holds(Some(&pane), &agent, None),
        Err(InputBlockReason::ScreenUnread)
    );
    assert_eq!(
        holds(None, &agent, Some(PROMPT)),
        Err(InputBlockReason::NoTerminal)
    );
    pane.agents[0].provider = "nobody".parse().unwrap();
    assert_eq!(
        holds(Some(&pane), &pane.agents[0], Some(PROMPT)),
        Err(InputBlockReason::HarnessUnavailable)
    );
}

#[test]
fn a_running_agent_whose_screen_asks_reads_as_input() {
    let mut pane = shown_in("asking", "running");
    screen_prompts::apply(&mut pane, &Stub::new(Some(DIALOG)), &HashMap::new());
    assert_eq!(pane.agents[0].state, State::Input);
    assert_eq!(pane.agents[0].detail, screen_prompts::DETAIL);

    // One that cannot be read keeps its status, and is not asked every pass.
    let mut pane = shown_in("unread", "running");
    let host = Stub::new(None);
    screen_prompts::apply(&mut pane, &host, &HashMap::new());
    screen_prompts::apply(&mut pane, &host, &HashMap::new());
    assert_eq!(pane.agents[0].state, State::Running);
    assert_eq!(host.captures(), 1);
}

/// Claude's question on a model switch, which its Mod names for the screen to show.
#[test]
fn a_dialog_its_mod_cannot_see_stays_open_while_its_terminal_cannot_be_read() {
    let unseen: Dialog = serde_json::from_value(serde_json::json!({
        "id": "c".repeat(32), "asks": true, "question": "Trust this", "options": [],
    }))
    .unwrap();
    let named = HashMap::from([(1, unseen.clone())]);
    let read = |id: &str, updated_ms: i64, host: &Stub| {
        let mut pane = shown_in(id, "running");
        pane.agents[0].updated_ms = updated_ms;
        screen_prompts::apply(&mut pane, host, &named);
        pane.agents[0].state
    };
    let (open, unread) = (Stub::new(Some(DIALOG)), Stub::new(None));
    assert_eq!(read("switch", 1, &open), State::Input);
    // Its reading is over a second old, and its status changed meanwhile.
    screen_prompts::expire();
    assert_eq!(read("switch", 2, &unread), State::Input);
    assert_eq!(unread.captures(), 1);
    assert_eq!(read("switch", 3, &unread), State::Input);
    assert_eq!(unread.captures(), 1, "not asked every pass");
    screen_prompts::expire();
    assert_eq!(
        read("switch", 3, &Stub::new(Some(PROMPT))),
        State::Running,
        "read again: it closed"
    );
    // Never read: nothing is known of it, and that is what is said.
    assert_eq!(read("never", 1, &unread), State::Running);
    let pane = shown_in("never", "running");
    let told = |host: &Stub| dialogs::on_pane(&unseen, &pane.agents[0], Some(&pane), host);
    assert_eq!(
        InputBlockReason::from_error(told(&unread).unwrap_err()),
        InputBlockReason::ScreenUnread
    );
    assert!(told(&open).unwrap());
    assert!(!told(&Stub::new(Some(PROMPT))).unwrap());
}

#[test]
fn a_typed_prompt_is_looked_for_and_an_interrupt_goes_by_the_screen() {
    let pane = shown_in("typed", "running");
    let agent = &pane.agents[0];
    let host = Stub::new(Some("> hello\n"));
    let before = screen_input::before(agent, Some(&pane), &host, "hello").unwrap();
    assert!(matches!(before, Some((_, Typed::Submitted))), "{before:?}");
    assert!(screen_input::before(agent, Some(&pane), &Stub::new(None), "hello").is_err());

    let stop = |host: &Stub| {
        screen_input::interrupt(agent, &pane, Arc::new(host.clone()), Box::new(host.clone()))
            .unwrap()
    };
    let unread = Stub::new(None);
    assert_eq!(stop(&unread), screen_input::Stop::Unread);
    assert!(unread.typed().is_empty());
    let working = Stub::new(Some("working\n"));
    assert!(screen_input::runs_on_screen(agent, Some(&pane), &working));
    assert_eq!(stop(&working), screen_input::Stop::Sent);
    assert_eq!(working.typed(), ["escape"]);
}
