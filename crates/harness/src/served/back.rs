//! Reading a transcript back from its end: its complete lines, newest first,
//! and the searches of it that may go far, each within its time.

use anyhow::{Result, ensure};
use std::{
    fs::File,
    ops::ControlFlow,
    os::unix::fs::FileExt,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

use super::transcripts::MAX_LINE_BYTES;
use crate::rpc::{Unavailable, caller_left};

/// How much is read at a time: what is near the end costs little, whatever
/// the file's size.
const WINDOW: u64 = 2 * 1024 * 1024;
/// How many searches run at once; another waits its turn, within its time.
const AT_ONCE: usize = 4;
/// How many of them look for final replies: however many of those are asked
/// for, the chats' own searches find a turn.
const FINALS_AT_ONCE: usize = 2;

/// What a search is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum For {
    /// A chat's place in its transcript, or a call of its tools.
    Chat,
    /// The records of final replies.
    Finals,
}

/// The searches that run now.
struct Running {
    chat: usize,
    finals: usize,
}

impl Running {
    fn of(&mut self, what: For) -> &mut usize {
        match what {
            For::Chat => &mut self.chat,
            For::Finals => &mut self.finals,
        }
    }

    fn full(&self, what: For) -> bool {
        self.chat + self.finals >= AT_ONCE || (what == For::Finals && self.finals >= FINALS_AT_ONCE)
    }
}

vendetta_instance::instance_local! {
    static SEARCHES: (Mutex<Running>, Condvar) =
        (Mutex::new(Running { chat: 0, finals: 0 }), Condvar::new());
}

/// One of the [`AT_ONCE`] searches, until dropped.
struct Turn(For);

impl Turn {
    fn by(what: For, until: Instant) -> Option<Self> {
        let (running, ended) = &*SEARCHES;
        let running = running.lock().unwrap_or_else(|error| error.into_inner());
        let wait = until.saturating_duration_since(Instant::now());
        let (mut running, _) = ended
            .wait_timeout_while(running, wait, |running| running.full(what))
            .unwrap_or_else(|error| error.into_inner());
        if running.full(what) {
            return None;
        }
        *running.of(what) += 1;
        Some(Self(what))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let (running, ended) = &*SEARCHES;
        let mut running = running.lock().unwrap_or_else(|error| error.into_inner());
        *running.of(self.0) -= 1;
        // Not every one that waits may take it.
        ended.notify_all();
    }
}

#[cfg(test)]
thread_local! {
    /// How many searches this thread made.
    pub(super) static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The error of what a search did not reach in its time: never "not there".
pub(super) fn out_of_time() -> anyhow::Error {
    Unavailable("the transcript could not be searched in the time it has".into()).into()
}

/// [`lines`], for a search that may go far: one of a few at once, and ended
/// after `time`, its wait included, or once its caller has left. What it
/// did not reach by then it does not know ([`out_of_time`]).
pub(super) fn search(
    what: For,
    file: &File,
    len: u64,
    within: u64,
    time: Duration,
    each: impl FnMut(u64, &[u8]) -> ControlFlow<()>,
) -> Result<()> {
    #[cfg(test)]
    MADE.set(MADE.get() + 1);
    let until = Instant::now() + time;
    let turn = Turn::by(what, until);
    let over = || Instant::now() >= until || caller_left();
    if turn.is_none() || !read_back(file, len, within, (WINDOW, MAX_LINE_BYTES), over, each)? {
        return Err(out_of_time());
    }
    Ok(())
}

/// Each complete line within the last `within` bytes of the file's first
/// `len`, newest first, with where it starts, until `each` breaks. A line
/// longer than a record may be is passed over, and one cut by either end is
/// none.
pub(super) fn lines(
    file: &File,
    len: u64,
    within: u64,
    each: impl FnMut(u64, &[u8]) -> ControlFlow<()>,
) -> Result<()> {
    read_back(file, len, within, (WINDOW, MAX_LINE_BYTES), || false, each).map(drop)
}

/// [`lines`], a window of the given size at a time, of lines of at most the
/// given length, asking before each window whether it is `over`: `false` when
/// that ended it.
fn read_back(
    file: &File,
    len: u64,
    within: u64,
    (window_size, max_line): (u64, usize),
    over: impl Fn() -> bool,
    mut each: impl FnMut(u64, &[u8]) -> ControlFlow<()>,
) -> Result<bool> {
    let floor = len.saturating_sub(within);
    // What was read of the line the last window began inside, which is none
    // of a line over the limit: its rest is passed over.
    let mut rest = Vec::new();
    let mut over_long = false;
    let mut end = len;
    while end > floor {
        if over() {
            return Ok(false);
        }
        let start = end.saturating_sub(window_size).max(floor);
        let mut window = vec![0; (end - start) as usize];
        file.read_exact_at(&mut window, start)?;
        // Only a window at the file's start begins with a whole line.
        let first = if start == 0 {
            Some(0)
        } else {
            window
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|at| at + 1)
        };
        end = start;
        if over_long {
            // Its last newline ends the line before the over-long one.
            let whole = window.iter().rposition(|byte| *byte == b'\n');
            window.truncate(whole.map_or(0, |at| at + 1));
            over_long = whole.is_none();
        } else {
            window.append(&mut rest);
        }
        let Some(first) = first.filter(|_| !over_long) else {
            over_long |= window.len() > max_line;
            rest = if over_long { Vec::new() } else { window };
            continue;
        };
        let mut next = window.len();
        for line in window[first..].split_inclusive(|byte| *byte == b'\n').rev() {
            next -= line.len();
            // The last line may still be written: it is not a record yet.
            if line.ends_with(b"\n")
                && line.len() <= max_line
                && each(start + next as u64, line).is_break()
            {
                return Ok(true);
            }
        }
        window.truncate(first);
        rest = window;
    }
    Ok(true)
}

/// The end of the last complete line within the file's first `len` bytes.
pub(super) fn complete_end(file: &File, len: u64) -> Result<u64> {
    let end = last_newline(file, len)?;
    ensure!(
        end.is_some() || len <= MAX_LINE_BYTES as u64,
        "Transcript record exceeds the 16 MiB safety limit"
    );
    Ok(end.unwrap_or(0))
}

/// The line that ends at `offset`, empty at the file's start; `None` when
/// none ends there. Of a line over the limit, its last part.
pub(super) fn line_before(file: &File, offset: u64) -> Result<Option<Vec<u8>>> {
    if offset == 0 {
        return Ok(Some(Vec::new()));
    }
    let start = last_newline(file, offset - 1)?
        .unwrap_or((offset - 1).saturating_sub(MAX_LINE_BYTES as u64));
    let mut line = vec![0; (offset - start) as usize];
    file.read_exact_at(&mut line, start)?;
    Ok(line.ends_with(b"\n").then_some(line))
}

/// The end of the last newline before `len`, looked for no further back than
/// a record's bound.
fn last_newline(file: &File, len: u64) -> Result<Option<u64>> {
    let lower = len.saturating_sub(MAX_LINE_BYTES as u64);
    let mut end = len;
    let mut buffer = [0u8; 8192];
    while end > lower {
        let start = lower.max(end.saturating_sub(buffer.len() as u64));
        let slice = &mut buffer[..(end - start) as usize];
        file.read_exact_at(slice, start)?;
        if let Some(position) = slice.iter().rposition(|byte| *byte == b'\n') {
            return Ok(Some(start + position as u64 + 1));
        }
        end = start;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::unavailable;
    use std::{cell::Cell, io::Write};

    fn file_of(text: &str) -> (File, u64) {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(text.as_bytes()).unwrap();
        (file, text.len() as u64)
    }

    /// The lines read back by windows of `window` bytes, each checked to be
    /// where it was said to start.
    fn read(text: &str, within: u64, window: u64, max_line: usize) -> Vec<String> {
        let (file, len) = file_of(text);
        let mut seen = Vec::new();
        let whole = read_back(
            &file,
            len,
            within,
            (window, max_line),
            || false,
            |start, line| {
                let line = String::from_utf8(line.to_vec()).unwrap();
                assert!(text[start as usize..].starts_with(&line));
                seen.push(line);
                ControlFlow::Continue(())
            },
        );
        assert!(whole.unwrap());
        seen
    }

    #[test]
    fn every_complete_line_is_read_once_newest_first_whatever_the_window() {
        let lines: Vec<String> = (0..500).map(|n| format!("{{\"n\":{n}}}\n")).collect();
        let text = format!("{}{{\"partial\"", lines.concat());
        let newest_first: Vec<String> = lines.iter().rev().cloned().collect();
        for window in [1, 7, 4096, 1 << 20] {
            assert_eq!(read(&text, u64::MAX, window, 1 << 20), newest_first);
        }
        // Within a bound, the line it cuts is none.
        assert_eq!(read(&text, 25, 4096, 1 << 20), newest_first[..1]);
    }

    #[test]
    fn a_line_longer_than_a_window_is_whole_and_one_over_the_limit_is_passed_over() {
        let long = format!("{}\n", "a".repeat(10_000));
        let huge = format!("{}\n", "b".repeat(100_000));
        let text = format!("first\n{long}{huge}last\n{long}{huge}");
        for window in [1000, 1024, 70_000, 1 << 20] {
            assert_eq!(
                read(&text, u64::MAX, window, 64 * 1024),
                [&long, "last\n", &long, "first\n"],
                "{window}"
            );
        }
    }

    #[test]
    fn reading_ends_at_the_line_that_breaks_it() {
        let (file, len) = file_of("one\ntwo\nthree\n");
        let mut seen = Vec::new();
        lines(&file, len, len, |start, line| {
            seen.push(start);
            if line == b"two\n" {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .unwrap();
        assert_eq!(seen, [8, 4]);
    }

    #[test]
    fn a_search_out_of_its_time_is_not_now_whatever_it_had_read() {
        let (file, len) = file_of(&"line\n".repeat(1000));
        // Over before the third window.
        let asked = Cell::new(0);
        let mut seen = 0;
        let whole = read_back(
            &file,
            len,
            len,
            (100, 100),
            || asked.replace(asked.get() + 1) == 2,
            |_, _| {
                seen += 1;
                ControlFlow::Continue(())
            },
        );
        assert!(!whole.unwrap());
        assert!(seen > 0 && seen < 1000);
        let none = search(
            For::Chat,
            &file,
            len,
            len,
            Duration::ZERO,
            |_, _| unreachable!(),
        );
        assert!(unavailable(&none.unwrap_err()));
    }

    #[test]
    fn a_search_past_the_most_at_once_waits_its_turn_within_its_time() {
        let (file, len) = file_of("line\n");
        let (soon, long) = (Duration::from_millis(20), Duration::from_secs(60));
        let turns = |what, count| -> Vec<Turn> {
            (0..count)
                .map(|_| Turn::by(what, Instant::now() + long).unwrap())
                .collect()
        };
        let search =
            |what, time| search(what, &file, len, len, time, |_, _| ControlFlow::Break(()));
        let mut running = turns(For::Chat, AT_ONCE);
        assert!(unavailable(&search(For::Chat, soon).unwrap_err()));
        std::thread::scope(|scope| {
            let search = &search;
            let waiting =
                [For::Finals, For::Chat].map(|what| scope.spawn(move || search(what, long)));
            running.pop();
            for one in waiting {
                one.join().unwrap().unwrap();
            }
        });
        drop(running);
        // However many finals are looked for, a chat's search finds a turn.
        let finals = turns(For::Finals, FINALS_AT_ONCE);
        assert!(unavailable(&search(For::Finals, soon).unwrap_err()));
        let chats = turns(For::Chat, AT_ONCE - FINALS_AT_ONCE);
        drop((finals, chats));
        // Each gave its turn back.
        let running = SEARCHES.0.lock().unwrap();
        assert_eq!((running.chat, running.finals), (0, 0));
    }
}
