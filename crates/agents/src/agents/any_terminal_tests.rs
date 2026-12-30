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
use vendetta_harness::native::{Dialog, DialogChoice, Typed};
use vendetta_protocol::{InputBlockReason, State};

const DIALOG: &str = "Trust this folder?\n1. Yes\n2. No\n";
const PROMPT: &str = "ready\n";

/// A terminal of one pane showing `screen`, `None` when it cannot be read; a
/// key makes it show `then`: its prompt, as when the key closed its dialog.
#[derive(Clone)]
pub(super) struct Stub(Arc<Mutex<Shown>>);

struct Shown {
    screen: Option<&'static str>,
    then: Option<&'static str>,
    /// What it shows from its nth reading on.
    turns: Option<(usize, &'static str)>,
    /// What it shows from the second reading after a key.
    again: Option<&'static str>,
    captures: usize,
    typed: Vec<String>,
    /// The title drawn with the screen, which the listing may not have yet.
    title: Option<&'static str>,
}

impl Stub {
    pub(super) fn new(screen: Option<&'static str>) -> Self {
        Self(Arc::new(Mutex::new(Shown {
            screen,
            then: Some(PROMPT),
            turns: None,
            again: None,
            captures: 0,
            typed: Vec::new(),
            title: None,
        })))
    }
    fn then(self, then: Option<&'static str>) -> Self {
        self.0.lock().unwrap().then = then;
        self
    }
    fn titled(self, title: &'static str) -> Self {
        self.0.lock().unwrap().title = Some(title);
        self
    }
    pub(super) fn typed(&self) -> Vec<String> {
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
        if let Some(again) = shown.again {
            shown.turns = Some((shown.captures + 2, again));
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
        if let Some((_, turned)) = shown.turns.filter(|(nth, _)| shown.captures >= *nth) {
            shown.screen = Some(turned);
        }
        shown.screen.map(str::to_owned).context("cannot be read")
    }
    fn screen(&self, pane: &Pane) -> Result<Screen> {
        let title = self.0.lock().unwrap().title.map(str::to_owned);
        Ok(Screen {
            title,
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
        Ok("project".into())
    }
    /// `refused` surely starts nothing; of anything else, kept as typed, that is not known.
    fn place(&self, _: &str, _: LaunchDestination<'_>, command: &[&str]) -> Result<LaunchReceipt> {
        if command == ["refused"] {
            return Err(super::launch::NothingStarted("Taken".into()).into());
        }
        let command = command.iter().map(|part| (*part).to_owned());
        self.0.lock().unwrap().typed.extend(command);
        anyhow::bail!("no answer")
    }
    fn master_receipt(&self, _: &TerminalRef) -> Result<super::master_start::Receipt> {
        unreachable!()
    }
}

/// An agent of the harness that reads its screen, in pane `id` of a terminal
/// that is not tmux.
pub(super) fn shown_in(id: &str, state: &str) -> Pane {
    shown_of(vendetta_layers_testing::SCREENED, id, state)
}

fn shown_of(harness: &str, id: &str, state: &str) -> Pane {
    vendetta_layers_testing::serve();
    let agent: Agent = serde_json::from_value(serde_json::json!({
        "provider": harness, "title": "", "pid": 1, "session_id": "",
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

/// What stood in the prompt before it and the message are one in the transcript:
/// that proves it, and no other message that only ends as it does.
#[test]
fn a_message_behind_what_stood_in_the_prompt_is_proven_by_both_together() {
    use super::prompts::{Proof, Target, Watch};
    let pane = shown_in("%stood", "idle");
    let directory = tempfile::tempdir().unwrap();
    // SAFETY: tests run in processes of their own (nextest).
    unsafe { std::env::set_var("FIXTURE_AGENT_DIR", directory.path()) };
    let sessions = directory.path().join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let says = |said: &str| {
        let header = serde_json::json!({"type": "session", "id": "s", "cwd": "/w"});
        let said =
            serde_json::json!({"type": "message", "message": {"role": "user", "content": said}});
        std::fs::write(sessions.join("1_s.jsonl"), format!("{header}\n{said}\n")).unwrap();
    };
    let target = Target {
        boot: "boot".into(),
        provider: vendetta_layers_testing::RECORDED.parse().unwrap(),
        pid: 1,
        start: "1".into(),
        session_id: "s".into(),
        conversation_key: "s".into(),
    };
    let watch = Watch::transcript(&target, "ok");
    let proof = Proof::of(&target, "ok", watch.as_ref()).unwrap();
    says("make it ok");
    for whole in [None, Some("itok"), Some("it ok")] {
        assert!(!proof.shown(whole), "{whole:?}");
    }
    says("make itok");
    assert!(!proof.shown(None));

    let host = Stub::new(Some("❯ make it\n"));
    let agent = &pane.agents[0];
    let before = screen_input::before(agent, Some(&pane), &host, "ok").unwrap();
    host.0.lock().unwrap().screen = Some("working");
    let text = ("ok", Some(&proof));
    screen_input::confirm(agent, Some(&pane), &host, &host, text, before, None).unwrap();
}

#[test]
fn a_dialog_holds_typed_input_and_an_unread_screen_is_no_clear_one() {
    let pane = shown_in("held", "idle");
    let agent = &pane.agents[0];
    for check in [dialogs::settled_hold, dialogs::settled_undismissible_hold] {
        let held = check(agent, Some(&pane), &Stub::new(Some(DIALOG))).unwrap();
        assert_eq!(held, Some(InputBlockReason::TerminalPrompt));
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
    let dialogs::Open {
        dialog: open,
        unread,
        ..
    } = dialogs::shown(agent, start, Some(pane), host).unwrap();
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
        dialogs::Open {
            unread: true,
            ..dialogs::Open::default()
        }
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
}

#[test]
fn a_harness_that_cannot_be_asked_is_told_apart_from_an_unread_screen() {
    let mut pane = shown_in("harnessless", "idle");
    pane.agents[0].provider = "nobody".parse().unwrap();
    let host = Stub::new(Some(PROMPT));
    let unknown = dialogs::settled_hold(&pane.agents[0], Some(&pane), &host).unwrap_err();
    assert_eq!(
        InputBlockReason::from_error(unknown),
        InputBlockReason::HarnessUnavailable
    );
}

/// One whose harness reads what has its terminal's keys: a prompt that may not
/// be there, or has something in it, takes nothing.
#[test]
fn only_an_empty_prompt_takes_input_where_its_harness_can_tell() {
    let pane = shown_of(vendetta_layers_testing::KEYED, "keys", "idle");
    let agent = &pane.agents[0];
    for (screen, holds) in [
        (">\n", None),
        ("> half a message\n", Some(InputBlockReason::TerminalDraft)),
        (DIALOG, Some(InputBlockReason::TerminalPrompt)),
        ("approve\n", Some(InputBlockReason::Approval)),
        ("\n", Some(InputBlockReason::TerminalUnknown)),
    ] {
        let host = Stub::new(Some(screen));
        let read = dialogs::held(agent, Some(&pane), &host).unwrap();
        assert_eq!(read, holds, "{screen}");
        let put = dialogs::pane_blocker(agent, Some(&pane), &host).unwrap();
        assert_eq!(put.is_some(), screen == DIALOG, "{screen}: {put:?}");
        // What the chat holds a message by, where no card can.
        let told = dialogs::shown(agent, "1", Some(&pane), &host).unwrap();
        assert_eq!(told.held, holds.filter(|_| screen != DIALOG), "{screen}");
    }
    let unread = dialogs::held(agent, Some(&pane), &Stub::new(None)).unwrap_err();
    assert_eq!(
        InputBlockReason::from_error(unread),
        InputBlockReason::ScreenUnread
    );
}

/// What Vendetta itself left unsent holds no message; a draft of the owner's
/// that starts so does.
#[test]
fn an_unsent_paste_is_no_draft_until_the_prompt_was_empty() {
    let pane = shown_of(vendetta_layers_testing::KEYED, "unsent", "idle");
    let held = |screen| {
        let host = Stub::new(Some(screen));
        dialogs::held(&pane.agents[0], Some(&pane), &host).unwrap()
    };
    let draft = Some(InputBlockReason::TerminalDraft);
    assert_eq!(held("> sent by us, from afar\n"), draft);
    let ours = |cut| {
        let text = "sent by us, from afar".into();
        screen_input::left_unsent(&pane, screen_input::Unsent { text, cut });
    };
    ours(false);
    assert_eq!(held("> sent by us, from afar\n"), None);
    assert_eq!(held("> sent by us, from afar, and more\n"), draft);
    assert_eq!(held(DIALOG), Some(InputBlockReason::TerminalPrompt));
    assert_eq!(held("> sent by us, from afar\n"), None);
    assert_eq!(held(">\n"), None);
    assert_eq!(held("> sent by us, from afar\n"), draft, "typed since");
    ours(false);
    assert_eq!(held("> sent\n"), draft);
    ours(true);
    assert_eq!(held("> sent by us, from\n"), None, "what is left of it");
    assert_eq!(held("> sent\n"), draft, "a word anyone may type");
    assert_eq!(held("> set\n"), draft);
}

/// A prompt of lines, which each Ctrl+U takes the last of; its looks and keys
/// fail at some counts.
struct Lines {
    lines: Mutex<Vec<&'static str>>,
    looks: Mutex<usize>,
    keys: Mutex<usize>,
    unread: std::ops::Range<usize>,
    lost: std::ops::Range<usize>,
}

impl Lines {
    fn new(lines: &[&'static str]) -> Self {
        Self {
            lines: Mutex::new(lines.to_vec()),
            looks: Mutex::new(0),
            keys: Mutex::new(0),
            unread: 0..0,
            lost: 0..0,
        }
    }
    fn holds(&self, text: &str) -> Result<Option<vendetta_harness::native::Holds>> {
        use vendetta_harness::native::Holds;
        let mut looks = self.looks.lock().unwrap();
        *looks += 1;
        anyhow::ensure!(!self.unread.contains(&*looks), "cannot be read");
        let own = self.lines.lock().unwrap().join("\n");
        Ok(Some(match own.as_str() {
            "" => Holds::Empty,
            own if own == text => Holds::Text,
            own => Holds::Draft {
                command: false,
                starts: text.strip_prefix(own).map_or(0, |_| own.len()),
            },
        }))
    }
}

struct Killing<'a>(&'a Lines);

impl Input for Killing<'_> {
    fn submit(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    fn key(&self, key: KeyPress) -> Result<()> {
        let mut keys = self.0.keys.lock().unwrap();
        *keys += 1;
        anyhow::ensure!(!self.0.lost.contains(&*keys), "lost");
        assert!(key.ctrl);
        if key.key == "u" {
            self.0.lines.lock().unwrap().pop();
        }
        Ok(())
    }
    fn paste(&self, _: &str) -> Result<()> {
        unreachable!()
    }
}

/// A look or a key that fails is tried again, and what is left at the end is
/// known by its start, so the next send takes that back.
#[test]
fn a_paste_is_taken_back_past_a_look_or_a_key_that_fails() {
    use screen_input::{TakenBack, Unsent, take_back};
    let instance = vendetta_instance::Instance::new("take-back");
    let _entered = instance.enter();
    let text: Vec<&str> = "a b c d e f g h i j k l m n o p q r s t"
        .split(' ')
        .collect();
    let ours = |cut| Unsent {
        text: text.join("\n"),
        cut,
    };
    let back = |its: &Lines, cut| take_back(&Killing(its), |text| its.holds(text), &ours(cut));
    for (unread, lost) in [(2..4, 0..0), (0..0, 2..5), (3..4, 9..11)] {
        let mut its = Lines::new(&text);
        (its.unread, its.lost) = (unread, lost);
        assert_eq!(back(&its, false), TakenBack::Yes);
        assert!(its.lines.lock().unwrap().is_empty());
    }
    let mut its = Lines::new(&text);
    its.lost = 5..usize::MAX;
    // Only this one lasts until the limit, so the others keep the real one.
    instance.set_var("VENDETTA_TEST_TAKE_BACK_MS", "100");
    assert_eq!(back(&its, false), TakenBack::Part);
    instance.set_var("VENDETTA_TEST_TAKE_BACK_MS", "5000");
    assert_eq!(its.lines.lock().unwrap().len(), text.len() - 4);
    its.lost = 0..0;
    assert_eq!(back(&its, false), TakenBack::No);
    assert_eq!(back(&its, true), TakenBack::Yes);
    // The owner's own.
    let its = Lines::new(&["a", "word"]);
    assert_eq!(back(&its, true), TakenBack::No);
    assert_eq!(*its.keys.lock().unwrap(), 0);
}

/// One reading of a screen half drawn does not say that Esc closed it.
#[test]
fn a_view_that_shows_again_after_esc_was_not_closed() {
    let instance = vendetta_instance::Instance::new("half-drawn");
    instance.set_var("VENDETTA_TEST_DIALOG_CLOSE_MS", "500");
    let _entered = instance.enter();
    let pane = shown_of(vendetta_layers_testing::KEYED, "half-drawn", "idle");
    let agent = &pane.agents[0];
    let id = asked(agent, "1", &pane, &Stub::new(Some(DIALOG))).id;
    let answer = |host: &Stub| {
        let esc = DialogChoice::Option(2);
        dialogs::answer(agent, "1", Some(&pane), host, &id, &esc).unwrap()
    };
    let host = Stub::new(Some(DIALOG)).then(Some("\n"));
    host.0.lock().unwrap().again = Some(DIALOG);
    assert!(matches!(answer(&host), dialogs::Outcome::NotClosed));
}

/// Esc does something else in the transcript: only the key it lists closes it.
#[test]
fn a_text_over_the_whole_screen_is_closed_by_its_own_key() {
    let pane = shown_of(vendetta_layers_testing::KEYED, "pages", "idle");
    let agent = &pane.agents[0];
    let host = Stub::new(Some("pages\n1. fix it\n")).then(Some(">\n"));
    let shown = asked(agent, "1", &pane, &host);
    assert_eq!(shown.options[0].label, "Dismiss (q)");
    let first = DialogChoice::Option(0);
    let outcome = dialogs::answer(agent, "1", Some(&pane), &host, &shown.id, &first).unwrap();
    assert_eq!(outcome, dialogs::Outcome::Answered);
    assert_eq!(host.typed(), ["q"]);
}

/// Ctrl+C would close a menu and leave the turn running, and clear a draft.
#[test]
fn a_stop_is_typed_only_where_it_stops_the_turn() {
    let pane = shown_of(vendetta_layers_testing::KEYED, "stop", "running");
    let key = |screen| {
        let stop = screen_input::stop_key(&pane.agents[0], &pane, &Stub::new(screen));
        stop.map(|key| (key.key, key.ctrl))
    };
    assert_eq!(key(Some(">\n")), Ok(("c".into(), true)));
    assert_eq!(key(Some("> half\n")), Ok(("escape".into(), false)));
    for (screen, held) in [
        (DIALOG, InputBlockReason::TerminalPrompt),
        ("> /mod\n", InputBlockReason::TerminalDraft),
        ("\n", InputBlockReason::TerminalUnknown),
    ] {
        assert_eq!(key(Some(screen)), Err(held), "{screen}");
    }
    assert_eq!(key(Some("approve\n")), Err(InputBlockReason::Approval));
    assert_eq!(key(None), Err(InputBlockReason::ScreenUnread));
}

/// An agent of the harness that tells what has its terminal's keys, in a pane
/// listed with `title`.
fn keyed(id: &str, state: &str, title: &str) -> Pane {
    let mut pane = shown_of(vendetta_layers_testing::KEYED, id, state);
    pane.title = title.into();
    pane.agents[0].session_id = "s1".into();
    pane
}

/// A question with no event of its own shows by the pane's title, which alone
/// proves none, and is answered off the screen.
#[test]
fn a_question_only_the_terminal_shows_reads_as_one_and_is_answered_there() {
    let read = |pane: &mut Pane, host: &Stub| {
        screen_prompts::apply(pane, host, &HashMap::new());
        let agent = &pane.agents[0];
        (agent.state, agent.question_pending)
    };
    let host = Stub::new(Some(DIALOG));
    let mut pane = keyed("asks", "running", "ASKS | app");
    assert_eq!(read(&mut pane, &host), (State::Input, true));
    let agent = &pane.agents[0];
    let shown = asked(agent, "1", &pane, &host);
    let pick = DialogChoice::Option(0);
    let outcome = dialogs::answer(agent, "1", Some(&pane), &host, &shown.id, &pick).unwrap();
    assert_eq!(outcome, dialogs::Outcome::Answered);
    assert_eq!(host.typed(), ["enter"]);

    // The next one, though it offers the same, is not what they saw.
    let host = Stub::new(Some("Trust that folder?\n1. Yes\n2. No\n"));
    let next = asked(agent, "1", &pane, &host);
    assert_ne!(next.id, shown.id);
    let outcome = dialogs::answer(agent, "1", Some(&pane), &host, &shown.id, &pick).unwrap();
    assert_eq!(outcome, dialogs::Outcome::Refused("closed"));
    assert!(host.typed().is_empty());

    let approval = Stub::new(Some("approve\n"));
    let mut pane = keyed("approves", "running", "ASKS");
    assert_eq!(read(&mut pane, &approval), (State::Approval, false));
    // Its prompt has the keys: whatever its title asks can wait.
    let mut pane = keyed("later", "running", "ASKS");
    let prompt = Stub::new(Some(">\n"));
    assert_eq!(read(&mut pane, &prompt), (State::Running, false));
    // Told by its harness already, or not asking: never read.
    let quiet = Stub::new(Some(DIALOG));
    for (id, state, title) in [
        ("told", "approval", "ASKS"),
        ("works", "running", "app"),
        ("idles", "idle", "app"),
    ] {
        let mut pane = keyed(id, state, title);
        let state = pane.agents[0].state;
        assert_eq!(read(&mut pane, &quiet), (state, false), "{id}");
    }
    assert_eq!(quiet.captures(), 0);
    // One that never reported may ask before it does.
    let mut starts = keyed("starts", "idle", "app");
    starts.agents[0].session_id.clear();
    assert_eq!(read(&mut starts, &quiet), (State::Input, true));
}

/// The name the owner gave a pane hides the title its agent sets, which is read
/// with its screen then.
#[test]
fn a_question_in_a_pane_the_owner_named_goes_by_the_agents_own_title() {
    let read = |id: &str, state: &str, host: &Stub| {
        let mut pane = keyed(id, state, "ASKS the owner named it so");
        pane.title_fixed = true;
        screen_prompts::apply(&mut pane, host, &HashMap::new());
        pane.agents[0].state
    };
    let shown = |title| Stub::new(Some(DIALOG)).titled(title);
    for state in ["running", "idle"] {
        let was: State = serde_json::from_value(state.into()).unwrap();
        // A menu a command opened.
        let menu = shown("app");
        assert_eq!(read(&format!("menu {state}"), state, &menu), was);
        assert_eq!(read(&format!("menu {state}"), state, &menu), was);
        assert_eq!(menu.captures(), 1, "not every pass");
        let asks = shown("ASKS | app");
        assert_eq!(read(&format!("asks {state}"), state, &asks), State::Input);
    }
}

/// The answer is to the question the owner saw, whenever the terminal puts
/// another in its place.
#[test]
fn an_answer_never_goes_to_a_question_that_came_meanwhile() {
    let instance = vendetta_instance::Instance::new("race");
    instance.set_var("VENDETTA_TEST_OPENING_GRACE_MS", "5");
    let _entered = instance.enter();
    for harness in [
        vendetta_layers_testing::KEYED,
        vendetta_layers_testing::SCREENED,
    ] {
        let pane = shown_of(harness, "race", "idle");
        let agent = &pane.agents[0];
        // Its first option, and the Esc that closes it.
        for pick in [DialogChoice::Option(0), DialogChoice::Option(2)] {
            for other in ["Delete everything?\n1. Now\n2. Later\n", PROMPT, ">\n"] {
                let id = asked(agent, "1", &pane, &Stub::new(Some(DIALOG))).id;
                for nth in 1..=3 {
                    let host = Stub::new(Some(DIALOG));
                    host.0.lock().unwrap().turns = Some((nth, other));
                    let outcome =
                        dialogs::answer(agent, "1", Some(&pane), &host, &id, &pick).unwrap();
                    assert!(
                        matches!(outcome, dialogs::Outcome::Refused(_)),
                        "{harness} {nth} {other}: {outcome:?}"
                    );
                    assert!(host.typed().is_empty(), "{harness} {nth} {other}");
                }
            }
        }
    }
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

#[test]
fn whether_it_asks_goes_by_the_title_drawn_with_the_screen() {
    // As listed before the key that made it ask.
    let pane = keyed("now", "running", "app");
    let asks = |host: &Stub| screen_prompts::asks_now(&pane.agents[0], &pane, host);
    let shown = || Stub::new(Some("> \n"));
    assert_eq!(asks(&shown().titled("ASKS | app")), Some(true));
    assert_eq!(asks(&shown().titled("app")), Some(false));
    assert_eq!(asks(&shown()), None, "the terminal tells no title");
    assert_eq!(asks(&Stub::new(None).titled("app")), None, "unread");
}
