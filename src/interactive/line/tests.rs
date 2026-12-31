//! The prompt on a pseudo-terminal: each test runs [`asks`] again as a child on one, types at
//! it, and reads the screen it drew.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const CHILD: &str = "VENDETTA_TEST_PROMPT_CHILD";
const HELP: &str = "Some help";

/// The child's side: asks until it is told to stop, each answer a line on stdout, which is
/// a file. The value offered comes in the environment.
#[test]
fn asks() {
    let Ok(now) = std::env::var(CHILD) else {
        return;
    };
    println!("PID {}", std::process::id());
    let before = settings(std::io::stdin());
    if std::env::var_os("LIST").is_some() {
        let rows = vec!["alpha".to_owned(), "beta".to_owned()];
        super::super::pick("First list", rows, 0, "").unwrap();
    }
    if let Ok(key) = std::env::var("KEY") {
        let parts = crate::config_keys::parts(&key).unwrap();
        let node = crate::config_keys::node(&parts);
        let answer =
            super::super::value(&parts, node, super::super::toml_value(&now).as_ref()).unwrap();
        println!("ANSWER {answer:?}");
        return;
    }
    for at in 1.. {
        let answer = super::ask(&format!("key{at}:"), &now, HELP, |text| {
            text.contains("bad").then(|| "it takes no bad".to_owned())
        });
        println!("ANSWER {:?}", answer.unwrap());
        assert_eq!(settings(std::io::stdin()), before);
        if std::env::var_os("LIST").is_some() {
            let rows = vec!["alpha".to_owned(), "beta".to_owned()];
            super::super::pick("Last list", rows, 0, "").unwrap();
        }
    }
}

fn settings(terminal: impl std::os::fd::AsFd) -> String {
    let settings = rustix::termios::tcgetattr(terminal).unwrap();
    // Less macOS's own mark that typed keys wait to be read again, and the control modes,
    // where Linux's libc writes the speed once more.
    let local = settings.local_modes - rustix::termios::LocalModes::PENDIN;
    let (input, output) = (settings.input_modes, settings.output_modes);
    format!(
        "{input:?} {output:?} {local:?} {:?}",
        settings.special_codes
    )
}

/// The rows of `screen`, less the spaces that end them.
fn text(screen: &vt100::Screen) -> String {
    let (_, columns) = screen.size();
    let rows: Vec<String> = screen
        .rows(0, columns)
        .map(|row| row.trim_end().to_owned())
        .collect();
    rows.join("\n").trim_end().to_owned()
}

struct Terminal {
    child: Child,
    master: std::fs::File,
    slave: OwnedFd,
    output: Receiver<Vec<u8>>,
    screen: vt100::Parser,
    /// All that was drawn, as the terminal got it.
    drawn: Vec<u8>,
    stdout: tempfile::NamedTempFile,
}

impl Terminal {
    /// A prompt that offers `now`, on a terminal of this size.
    fn new(now: &str, columns: u16, rows: u16, set: &[(&str, &str)]) -> Self {
        let (mut master, mut slave) = (0, 0);
        // SAFETY: openpty writes the two descriptors it opens, owned here alone.
        let (master, slave) = unsafe {
            let null = std::ptr::null_mut();
            let opened = libc::openpty(&mut master, &mut slave, null, null.cast(), null.cast());
            assert_eq!(opened, 0, "openpty");
            for fd in [master, slave] {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            (
                std::fs::File::from_raw_fd(master),
                OwnedFd::from_raw_fd(slave),
            )
        };
        let size = rustix::termios::Winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        rustix::termios::tcsetwinsize(&slave, size).unwrap();
        let stdout = tempfile::NamedTempFile::new().unwrap();
        let (_, name) = concat!(module_path!(), "::asks").split_once("::").unwrap();
        // Under a shell, as the owner's: the terminal outlives what it runs.
        let other = set.iter().any(|(name, _)| *name == "OTHER");
        let mut command = Command::new("sh");
        command
            .args(["-c", "\"$@\"; echo \"ended $?\" >&2; read -r _", "sh"])
            .arg(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env_remove("TERM_PROGRAM")
            .env_remove("NO_COLOR")
            .env("TERM", "xterm-256color")
            .env(CHILD, now)
            .envs(set.iter().copied())
            .stdin(slave.try_clone().unwrap())
            .stdout(match other {
                true => std::process::Stdio::from(slave.try_clone().unwrap()),
                false => stdout.reopen().unwrap().into(),
            })
            .stderr(slave.try_clone().unwrap());
        // SAFETY: async-signal-safe calls alone.
        unsafe {
            command.pre_exec(move || {
                libc::setsid();
                if other {
                    // The shell leads no session, or it would take the terminal for its own.
                    let shell = libc::fork();
                    if shell > 0 {
                        // `spawn` waits for its pipe to close.
                        (3..256).for_each(|fd| _ = libc::close(fd));
                        libc::waitpid(shell, std::ptr::null_mut(), 0);
                        libc::_exit(0);
                    }
                    return Ok(());
                }
                match libc::ioctl(0, libc::TIOCSCTTY as _, 0) {
                    0 => Ok(()),
                    _ => Err(std::io::Error::last_os_error()),
                }
            });
        }
        let child = command.spawn().unwrap();
        let (sender, output) = channel();
        let mut reader = master.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = reader.read(&mut bytes) {
                if sender.send(bytes[..count].to_vec()).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            master,
            slave,
            output,
            screen: vt100::Parser::new(rows, columns, 0),
            drawn: Vec::new(),
            stdout,
        }
    }

    fn send(&mut self, keys: impl AsRef<[u8]>) {
        self.master.write_all(keys.as_ref()).unwrap();
    }

    fn contents(&self) -> String {
        text(self.screen.screen())
    }

    /// Reads what is drawn until the screen is as wanted.
    #[track_caller]
    fn until(&mut self, wanted: impl Fn(&vt100::Screen) -> bool) {
        while !wanted(self.screen.screen()) {
            let Ok(bytes) = self.output.recv_timeout(Duration::from_secs(10)) else {
                panic!("the screen stays\n{}", self.contents());
            };
            self.screen.process(&bytes);
            self.drawn.extend(bytes);
        }
    }

    #[track_caller]
    fn until_shown(&mut self, wanted: &str) {
        self.until(|screen| text(screen).contains(wanted));
    }

    /// Waits for the prompt numbered `at` and the help below it.
    #[track_caller]
    fn until_asked(&mut self, at: usize) {
        self.until(|screen| {
            text(screen)
                .split_once(&format!("? key{at}:"))
                .is_some_and(|(_, after)| after.contains("[Some help]"))
        });
    }

    /// Waits until the child has read all that was sent.
    fn until_read(&self) {
        let mut left = 1;
        let start = std::time::Instant::now();
        while left > 0 {
            assert!(
                start.elapsed().as_secs() < 10,
                "nobody reads: {}",
                self.contents()
            );
            // SAFETY: writes the count of unread bytes.
            unsafe { libc::ioctl(self.slave.as_raw_fd(), libc::FIONREAD, &mut left) };
            std::thread::yield_now();
        }
    }

    /// The answers so far, as Rust writes them, and nothing else of the prompts.
    fn answers(&self) -> Vec<String> {
        let said = std::fs::read_to_string(self.stdout.path()).unwrap();
        assert!(!said.contains("key"), "drawn on stdout: {said}");
        said.lines()
            .filter_map(|line| line.split_once("ANSWER "))
            .map(|(_, answer)| answer.to_owned())
            .collect()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        // macOS holds an ending process until its terminal's output is read: the thread does.
        let _ = self.child.wait();
    }
}

#[test]
fn keys_edit_the_offered_value() {
    let mut terminal = Terminal::new("one two", 80, 60, &[]);
    let cases = [
        ("\r", "one two"),
        // Ctrl+U, at the end and inside the line.
        ("\x15new\r", "new"),
        ("\x1b[D\x1b[D\x15new\r", "new"),
        ("\x17three\r", "one three"),
        ("\x01zero \x05 end\r", "zero one two end"),
        ("\x1b[H0\x1b[F1\r", "0one two1"),
        ("\x1bOH0\x1bOF1\r", "0one two1"),
        ("\x1b[D\x1b[D\x1b[C-\r", "one tw-o"),
        ("\x1b[A\x1b[B!\r", "one two!"),
        ("\t!\t\r", "one two!"),
        // Right at the end does not take the help in.
        ("\x1b[C!\r", "one two!"),
        // Alt+B is a word back; Alt+Q and F13 are nothing.
        ("\x1bb-\r", "one -two"),
        ("\x1bq\x1b[25~!\r", "one two!"),
        // Undo stops at the offered value.
        ("\x1f\x18\x15!\r", "one two!"),
        ("\x15Здравей 👋 日本\x7f語\r", "Здравей 👋 日語"),
        ("\x1b[200~ a\r\nb\r\x1b[201~\r", "one two a b"),
    ];
    for (at, (keys, _)) in cases.iter().enumerate() {
        terminal.until_asked(at + 1);
        terminal.send(keys);
    }
    terminal.until_asked(cases.len() + 1);
    let wanted: Vec<String> = cases
        .iter()
        .map(|(_, answer)| format!("Some({answer:?})"))
        .collect();
    assert_eq!(terminal.answers(), wanted);
}

#[test]
fn a_value_of_several_lines_keeps_them() {
    let mut terminal = Terminal::new("one\ntwo\n", 80, 24, &[]);
    terminal.until_asked(1);
    terminal.send("\r");
    terminal.until_asked(2);
    terminal.send("\x15\r");
    terminal.until_asked(3);
    assert_eq!(terminal.answers(), [r#"Some("one\ntwo\n")"#, r#"Some("")"#]);
}

#[test]
fn a_carriage_return_in_the_value_stays() {
    let key = ("KEY", "notifications.label");
    let mut terminal = Terminal::new(r#""one\rtwo\r""#, 80, 24, &[key]);
    terminal.until_shown("[");
    terminal.send("\r");
    terminal.until_shown("ended 0");
    assert_eq!(terminal.answers(), [r#"Some(["one\rtwo\r"])"#]);
}

#[test]
fn nothing_that_comes_with_a_byte_that_is_no_text_answers() {
    let long = "b".repeat(3000);
    let typed: &[&[u8]] = &[b" two\xff", b"!", b"\r"];
    let whole = [b"\x1b[200~a\xff", long.as_bytes(), b"\rc\rd\r\x1b[201~"].concat();
    // Its end mark arrives with the byte, or after it, or never.
    let short: &[&[u8]] = &[b"\x1b[200~a\xffb\rc\r\x1b[201~", b"\r"];
    let pieces: &[&[u8]] = &[
        b"\x1b[200~a\xff",
        long.as_bytes(),
        b"\r",
        b"c\r",
        b"\x1b[201~",
    ];
    let bare: &[&[u8]] = &[b"\xe9\r", b"\x1b", b"c\x03\x1c\x1a\r", b"\r"];
    let signals: &[&[u8]] = &[b"\xe9\r", b"\x03\x1c\x1a", b"\x04\r"];
    for sent in [typed, &[&whole], short, pieces, bare, signals] {
        let mut terminal = Terminal::new("one", 80, 40, &[]);
        terminal.until_asked(1);
        for piece in sent {
            terminal.send(piece);
            terminal.until_read();
        }
        terminal.until_shown("Ctrl+C goes on");
        assert!(terminal.answers().is_empty());
        terminal.send("\x03");
        terminal.until_asked(2);
        terminal.send("\r");
        terminal.until_asked(3);
        assert_eq!(terminal.answers(), ["None", r#"Some("one")"#]);
    }
}

/// A busy machine reads a key and the Ctrl+C typed after it at once.
#[test]
fn ctrl_c_read_with_what_came_before_it_goes_on() {
    for typed in ["\r\x03", "\x03\x03"] {
        let mut terminal = Terminal::new("one", 80, 24, &[]);
        terminal.until_asked(1);
        terminal.send(b"\xff");
        terminal.until_shown("Ctrl+C goes on");
        terminal.send(typed);
        terminal.until_asked(2);
        terminal.send("\r");
        terminal.until_asked(3);
        assert_eq!(terminal.answers(), ["None", r#"Some("one")"#]);
    }
}

/// Over a slow link the rest of a paste comes a while after a Ctrl+C in it.
#[test]
fn a_paste_that_stalls_after_a_ctrl_c_of_its_own_answers_nothing() {
    let mut terminal = Terminal::new("one", 80, 24, &[]);
    terminal.until_asked(1);
    terminal.send(b"\x1b[200~a\xff");
    terminal.until_shown("Ctrl+C goes on");
    terminal.send(b"b\x03");
    terminal.until_read();
    // sleep-ok: the stall itself, longer than a single key waits for what follows it.
    std::thread::sleep(Duration::from_millis(200));
    terminal.send(b"c\r\x1b[201~");
    terminal.until_read();
    terminal.send("\x03");
    terminal.until_asked(2);
    terminal.send("\r");
    terminal.until_asked(3);
    assert_eq!(terminal.answers(), ["None", r#"Some("one")"#]);
}

#[test]
fn ctrl_z_does_nothing() {
    let mut terminal = Terminal::new("one", 80, 24, &[]);
    terminal.until_asked(1);
    terminal.send("\x1a");
    terminal.until_read();
    terminal.send("!\r");
    terminal.until_asked(2);
    assert_eq!(terminal.answers(), [r#"Some("one!")"#]);
    // A stop would have drawn the line anew, on a terminal set again for pastes.
    let drawn = String::from_utf8_lossy(&terminal.drawn);
    assert_eq!(drawn.matches("\x1b[?2004h").count(), 2, "{drawn:?}");
}

#[test]
fn esc_and_ctrl_c_leave_the_prompt() {
    let mut terminal = Terminal::new("one", 80, 24, &[]);
    for (at, key) in ["\x1b", "\x03", "\x1b[D\x03", "\x15\x04"]
        .iter()
        .enumerate()
    {
        terminal.until_asked(at + 1);
        terminal.send(key);
    }
    terminal.until_asked(5);
    assert_eq!(terminal.answers(), ["None"; 4]);
    assert!(
        terminal.contents().starts_with(
            "? key1: one <canceled>\n? key2: one <canceled>\n? key3: one <canceled>\n"
        ),
        "{}",
        terminal.contents()
    );
}

#[test]
fn a_key_whose_bytes_come_apart_is_still_that_key() {
    let mut terminal = Terminal::new("one", 80, 24, &[(super::ESCAPE, "20000")]);
    terminal.until_asked(1);
    for part in ["\x1b", "[", "D", "\x1b", "b", "-\r"] {
        terminal.send(part);
        terminal.until_read();
    }
    terminal.until_asked(2);
    assert_eq!(terminal.answers(), [r#"Some("-one")"#]);
}

#[test]
fn a_wrong_value_says_why_and_stays() {
    let mut terminal = Terminal::new("one", 80, 24, &[]);
    terminal.until_asked(1);
    terminal.send(" bad\r");
    terminal.until_shown("? key1: one bad\n# it takes no bad\n[Some help]");
    terminal.send("\x17good\r");
    terminal.until_asked(2);
    assert_eq!(
        terminal.contents(),
        "> key1: one good\n? key2: one\n[Some help]"
    );
    assert_eq!(terminal.answers(), [r#"Some("one good")"#]);
}

#[test]
fn a_settings_value_is_asked_for_at_it() {
    let mut terminal = Terminal::new("50", 80, 24, &[("KEY", "schedules.keep_finished")]);
    terminal.until_shown("? schedules.keep_finished: 50\n[");
    terminal.send("\x15many\r");
    terminal.until_shown("? schedules.keep_finished: many\n# ");
    terminal.send("\x1b[D\x1512\r");
    terminal.until_shown("> schedules.keep_finished: 12\nended 0");
    assert_eq!(terminal.answers(), [r#"Some(["12"])"#]);
}

#[test]
fn a_long_value_is_drawn_whole_and_cleared() {
    // Rows of 20: the prompt takes 8.
    for (now, shown, cursor) in [
        (
            "Здравей, свят: дълъг ред",
            "? key1: Здравей, свя\nт: дълъг ред\n[Some help]",
            (1, 12),
        ),
        // The row has one column left, too few for the wide character.
        (
            "abcdefghijk日本",
            "? key1: abcdefghijk\n日本\n[Some help]",
            (1, 4),
        ),
        (
            "👋👋👋👋👋👋👋",
            "? key1: 👋👋👋👋👋👋\n👋\n[Some help]",
            (1, 2),
        ),
        // The row is full: the cursor is on the next one.
        (
            "abcdefghijkl",
            "? key1: abcdefghijkl\n\n[Some help]",
            (1, 0),
        ),
    ] {
        let mut terminal = Terminal::new(now, 20, 8, &[]);
        terminal.until(|screen| text(screen) == shown && screen.cursor_position() == cursor);
        // Typing and moving keep it in place.
        terminal.send("!\x7f\x01\x05");
        terminal.until(|screen| text(screen) == shown && screen.cursor_position() == cursor);
        terminal.send("\x01\x15");
        terminal.until(|screen| {
            text(screen) == "? key1:\n[Some help]" && screen.cursor_position() == (0, 8)
        });
    }
}

#[test]
fn the_cursor_is_after_joined_emoji() {
    // The screen here draws a family's members apart, as terminals told nothing of do; tmux
    // draws them as one.
    for (program, column) in [("", 14), ("tmux", 10)] {
        let mut terminal = Terminal::new(
            "👨\u{200d}👩\u{200d}👧",
            80,
            24,
            &[("TERM_PROGRAM", program)],
        );
        terminal.until_asked(1);
        terminal.until(|screen| screen.cursor_position() == (0, column));
    }
}

#[test]
fn colours_are_the_other_prompts_and_none_under_no_color() {
    let mut terminal = Terminal::new("one", 80, 24, &[]);
    terminal.until_asked(1);
    terminal.send(" bad\r");
    terminal.until_shown("# it takes no bad");
    let colour = |terminal: &Terminal, row, column| {
        let cell = terminal.screen.screen().cell(row, column).unwrap();
        cell.fgcolor()
    };
    use vt100::Color::{Default, Idx};
    let seen = [(0, 0), (0, 8), (1, 0), (2, 0)].map(|(row, at)| colour(&terminal, row, at));
    assert_eq!(seen, [Idx(10), Default, Idx(9), Idx(14)]);
    terminal.send("\x15x\r");
    terminal.until_asked(2);
    terminal.send("\x1b");
    terminal.until_asked(3);
    let seen = [(0, 0), (0, 8), (1, 12)].map(|(row, at)| colour(&terminal, row, at));
    assert_eq!(seen, [Idx(10), Idx(14), Idx(1)]);

    let mut terminal = Terminal::new("one", 80, 24, &[("NO_COLOR", "1")]);
    terminal.until_asked(1);
    terminal.send(" bad\r");
    terminal.until_shown("# it takes no bad");
    terminal.send("\x15x\r");
    terminal.until_asked(2);
    terminal.send("\x1b");
    terminal.until_asked(3);
    let drawn = String::from_utf8_lossy(&terminal.drawn).into_owned();
    assert!(!drawn.contains("\x1b[3"), "{drawn:?}");
    assert!(drawn.contains("<canceled>"));
}

#[test]
fn a_signal_that_ends_it_gives_the_terminal_back() {
    // Also on a terminal that is not its session's, where stdout is on it too.
    let (own, other): (&[_], &[_]) = (&[], &[("OTHER", "1")]);
    for (signal, set) in [
        (libc::SIGTERM, own),
        (libc::SIGHUP, own),
        (libc::SIGTERM, other),
    ] {
        let mut terminal = Terminal::new("one", 80, 24, set);
        let before = settings(&terminal.slave);
        terminal.until_asked(1);
        assert_ne!(settings(&terminal.slave), before);
        let mut said = std::fs::read_to_string(terminal.stdout.path()).unwrap();
        said += &terminal.contents();
        let pid = said.lines().find_map(|line| line.split_once("PID "));
        let pid = pid.unwrap().1.parse().unwrap();
        // SAFETY: the prompt's process, which its shell has not waited for.
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        terminal.until_shown(&format!("ended {}", 128 + signal));
        // The help is gone, and what follows starts a line of its own.
        let contents = terminal.contents();
        assert!(contents.contains("? key1: one\n"), "{contents}");
        assert!(!contents.contains(HELP), "{contents}");
        assert_eq!(settings(&terminal.slave), before);
        assert!(!terminal.screen.screen().bracketed_paste());
    }
}

#[test]
fn keys_that_came_with_a_lists_answer_reach_no_other_prompt() {
    let mut terminal = Terminal::new("one", 80, 24, &[("LIST", "1")]);
    terminal.until_shown("beta");
    terminal.send("\rbeta");
    terminal.until_asked(1);
    terminal.send("\r");
    terminal.until_shown("? Last list");
    terminal.send("\r");
    terminal.until_shown("> Last list alpha");
    assert_eq!(terminal.answers(), [r#"Some("one")"#]);
}

#[test]
fn a_terminal_that_moves_no_cursor_is_refused() {
    let mut terminal = Terminal::new("one", 80, 24, &[("TERM", "dumb")]);
    terminal.until_shown("give the value to `vendetta config set`");
    assert!(terminal.answers().is_empty());
}
