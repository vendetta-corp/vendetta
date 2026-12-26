//! The prompt a value is typed at: one line to edit, its help below it, drawn as the other
//! prompts (`inquire`'s) are. What is typed is kept in no history.

use anyhow::{Result, ensure};
use rustyline::completion::Completer;
use rustyline::error::ReadlineError;
use rustyline::highlight::{CmdKind, Highlighter};
use rustyline::hint::{Hint, Hinter};
use rustyline::history::MemHistory;
use rustyline::validate::{ValidationContext, ValidationResult, Validator};
use rustyline::{
    Behavior, Cmd, ColorMode, ConditionalEventHandler, Config, Context, Editor, Event,
    EventContext, EventHandler, GraphemeClusterMode, Helper, KeyEvent, Movement, RepeatCount,
};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::time::Duration;

// `inquire`'s colours.
const GREEN: u8 = 10;
const CYAN: u8 = 14;
const RED: u8 = 9;
const DARK_RED: u8 = 1;

/// How long an Esc waits for the rest of an arrow's or an Alt key's bytes. They are sent
/// together, so a slow link seldom parts them, and nobody sees the wait.
const ESCAPE_MS: u16 = 50;
/// Another wait, in tests.
const ESCAPE: &str = "VENDETTA_TEST_ESCAPE_MS";

/// Asks for a line, `now` offered to edit; none once the owner leaves it (Esc, Ctrl+C).
/// `problem` says what is wrong with an answer, which is then asked for again.
pub(super) fn ask(
    title: &str,
    now: &str,
    help: &str,
    problem: impl Fn(&str) -> Option<String>,
) -> Result<Option<String>> {
    // On these `rustyline` reads a bare line, with nothing offered: Enter would unset the key.
    let term = std::env::var("TERM").unwrap_or_default();
    ensure!(
        !["dumb", "cons25", "emacs"].contains(&term.to_lowercase().as_str()),
        "A terminal of type {term} can't edit a line: give the value to `vendetta config set`"
    );
    // Keys that came with the last answer, which `inquire` would give the next list.
    while crossterm::event::poll(Duration::ZERO)? {
        crossterm::event::read()?;
    }
    let escape = std::env::var(ESCAPE).ok().and_then(|ms| ms.parse().ok());
    let escape = escape.unwrap_or(ESCAPE_MS);
    let config = Config::builder()
        // The terminal itself: `rustyline` has no stderr, and stdout is for answers.
        .behavior(Behavior::PreferTerm)
        .keyseq_timeout(Some(escape))
        .bell_style(rustyline::config::BellStyle::None)
        .color_mode(match std::env::var_os("NO_COLOR") {
            Some(_) => ColorMode::Disabled,
            None => ColorMode::Enabled,
        })
        // tmux draws joined emoji as one, which `rustyline` does not know of it.
        .grapheme_cluster_mode(match std::env::var("TERM_PROGRAM").as_deref() {
            Ok("tmux") => GraphemeClusterMode::Unicode,
            _ => GraphemeClusterMode::from_env(),
        })
        .build();
    let left = Arc::new(AtomicBool::new(false));
    // A value of several lines keeps them; a line break in any other was pasted.
    let read = |text: &str| match now.contains(['\r', '\n']) {
        true => text.to_owned(),
        false => one_line(text),
    };
    let mut editor = Editor::with_history(config, MemHistory::new())?;
    editor.set_helper(Some(Field {
        help,
        problem: |text: &str| problem(&read(text)),
        wrong: RefCell::default(),
        answered: Cell::default(),
        typed: RefCell::default(),
        left: left.clone(),
    }));
    for key in [KeyEvent::from('\x1b'), KeyEvent::ctrl('C')] {
        let leave = EventHandler::Conditional(Box::new(Leave(left.clone())));
        editor.bind_sequence(key, leave);
    }
    editor.bind_sequence(KeyEvent::ctrl('U'), Cmd::Kill(Movement::WholeBuffer));
    // To `rustyline` the offered value is the first edit, and undone it would be empty.
    let undo = Event::KeySeq(vec![KeyEvent::ctrl('X'), KeyEvent::ctrl('U')]);
    for keys in [KeyEvent::ctrl('_').into(), undo] {
        editor.bind_sequence(keys, Cmd::Noop);
    }
    let prompt = format!("? {title} ");
    let styled = format!("{} {title} ", painted(GREEN, "?"));
    let restored = Restored::on_a_signal()?;
    let prompt = (prompt, styled);
    let mut line = editor.readline_with_initial(&prompt, (now, ""));
    // A byte that is no UTF-8: asked again with what was typed, over the help.
    while matches!(&line, Err(ReadlineError::Io(error)) if error.kind() == ErrorKind::InvalidData) {
        eprint!("\x1b[J");
        let typed = editor.helper().map(|field| field.typed.take());
        line = editor.readline_with_initial(&prompt, (&typed.unwrap_or_default(), ""));
    }
    drop(restored);
    match line {
        Ok(_) if left.load(Ordering::Relaxed) => Ok(None),
        Ok(line) => Ok(Some(read(&line))),
        // An interrupt from elsewhere, and Ctrl+D on an empty line.
        Err(ReadlineError::Interrupted | ReadlineError::Eof) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn painted(colour: u8, text: &str) -> String {
    format!("\x1b[38;5;{colour}m{text}\x1b[39m")
}

/// Pasted lines joined by spaces, as the chooser's one-line fields join them.
fn one_line(text: &str) -> String {
    if !text.contains(['\r', '\n']) {
        return text.to_owned();
    }
    let lines = text.split(['\r', '\n']).filter(|line| !line.is_empty());
    lines.collect::<Vec<_>>().join(" ")
}

/// Leaves the prompt. The line is accepted, so what is below it is cleared, and
/// [`Field::validate`] marks it.
struct Leave(Arc<AtomicBool>);

impl ConditionalEventHandler for Leave {
    fn handle(&self, _: &Event, _: RepeatCount, _: bool, _: &EventContext) -> Option<Cmd> {
        self.0.store(true, Ordering::Relaxed);
        Some(Cmd::AcceptLine)
    }
}

/// What is shown around the line.
struct Field<'a, P> {
    help: &'a str,
    problem: P,
    /// What was wrong with the last answer.
    wrong: RefCell<Option<String>>,
    answered: Cell<bool>,
    /// The line as it was last drawn.
    typed: RefCell<String>,
    left: Arc<AtomicBool>,
}

impl<P> Field<'_, P> {
    /// What stands after the line. The space first: where the line fills its row, it takes
    /// the terminal to the next one, where `rustyline` counts the cursor to be already.
    fn below(&self, paint: impl Fn(u8, &str) -> String) -> String {
        if self.left.load(Ordering::Relaxed) {
            return format!(" {}", paint(DARK_RED, "<canceled>"));
        }
        let wrong = self.wrong.borrow();
        let wrong = wrong.as_ref().map(|wrong| format!("# {wrong}\n"));
        let wrong = wrong.map_or_else(String::new, |wrong| paint(RED, &wrong));
        format!(" \n{wrong}{}", paint(CYAN, &format!("[{}]", self.help)))
    }

    fn plain(&self) -> String {
        self.below(|_, text| text.to_owned())
    }
}

/// Text below the line, which Right does not take into it.
struct Below(String);

impl Hint for Below {
    fn display(&self) -> &str {
        &self.0
    }

    fn completion(&self) -> Option<&str> {
        None
    }
}

impl<P> Hinter for Field<'_, P> {
    type Hint = Below;

    fn hint(&self, line: &str, _: usize, _: &Context<'_>) -> Option<Below> {
        self.typed.replace(line.to_owned());
        Some(Below(self.plain()))
    }
}

impl<P: Fn(&str) -> Option<String>> Validator for Field<'_, P> {
    fn validate(&self, line: &mut ValidationContext) -> rustyline::Result<ValidationResult> {
        if self.left.load(Ordering::Relaxed) {
            return Ok(ValidationResult::Valid(Some(self.plain())));
        }
        let wrong = (self.problem)(line.input());
        let valid = wrong.is_none();
        self.wrong.replace(wrong);
        Ok(match valid {
            true => ValidationResult::Valid(None),
            false => ValidationResult::Invalid(Some(self.plain())),
        })
    }
}

impl<P> Highlighter for Field<'_, P> {
    fn highlight<'l>(&self, line: &'l str, _: usize) -> Cow<'l, str> {
        match self.answered.get() && !self.left.load(Ordering::Relaxed) {
            true => painted(CYAN, line).into(),
            false => line.into(),
        }
    }

    fn highlight_prompt<'b, 's: 'b, 'p: 'b>(&'s self, prompt: &'p str, _: bool) -> Cow<'b, str> {
        match self.answered.get() && !self.left.load(Ordering::Relaxed) {
            true => prompt.replacen('?', ">", 1).into(),
            false => prompt.into(),
        }
    }

    fn highlight_hint<'h>(&self, _: &'h str) -> Cow<'h, str> {
        self.below(painted).into()
    }

    /// Told of each redraw; a forced one is of the line that was accepted.
    fn highlight_char(&self, _: &str, _: usize, kind: CmdKind) -> bool {
        self.answered.set(kind == CmdKind::ForcedRefresh);
        false
    }
}

impl<P> Completer for Field<'_, P> {
    type Candidate = String;
}

impl<P: Fn(&str) -> Option<String>> Helper for Field<'_, P> {}

/// The terminal's settings before the prompt, for [`restore`]; null outside one.
static BEFORE: AtomicPtr<libc::termios> = AtomicPtr::new(std::ptr::null_mut());
const ENDING: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGHUP];

/// While it lives, a signal that ends this process first gives the terminal back as it was.
struct Restored([libc::sighandler_t; 2]);

impl Restored {
    fn on_a_signal() -> Result<Self> {
        // SAFETY: tcgetattr fills the termios, plain data, and fails without a terminal.
        let before = unsafe {
            let mut before: libc::termios = std::mem::zeroed();
            ensure!(
                libc::tcgetattr(libc::STDIN_FILENO, &mut before) == 0,
                std::io::Error::last_os_error()
            );
            before
        };
        BEFORE.store(Box::into_raw(Box::new(before)), Ordering::SeqCst);
        // SAFETY: `restore` calls only async-signal-safe functions.
        Ok(Self(ENDING.map(|signal| unsafe {
            libc::signal(signal, restore as *const () as libc::sighandler_t)
        })))
    }
}

impl Drop for Restored {
    fn drop(&mut self) {
        for (signal, handler) in ENDING.into_iter().zip(self.0) {
            // SAFETY: the handler this signal had.
            unsafe { libc::signal(signal, handler) };
        }
        // The settings stay allocated: a handler on another thread may still read them.
        BEFORE.store(std::ptr::null_mut(), Ordering::SeqCst);
    }
}

extern "C" fn restore(signal: libc::c_int) {
    // Out of the help below the line, and bracketed paste off.
    const LEAVE: &[u8] = b"\x1b[J\x1b[?2004l\r\n";
    let before = BEFORE.load(Ordering::SeqCst);
    // SAFETY: async-signal-safe calls alone; `before` is never freed. The signal raised is
    // held until this returns, then ends the process as it would have.
    unsafe {
        // In the background, after Ctrl+Z, the terminal is the shell's, and this would stop.
        if !before.is_null() && libc::tcgetpgrp(libc::STDIN_FILENO) == libc::getpgrp() {
            libc::write(libc::STDERR_FILENO, LEAVE.as_ptr().cast(), LEAVE.len());
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, before);
        }
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

#[cfg(test)]
mod tests;
