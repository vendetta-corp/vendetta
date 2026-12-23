//! Writing to a peer without ever blocking a caller, and telling when the
//! peer stopped reading or answering.

use crate::{BACKOFF_FIRST, BACKOFF_MOST};
use std::{
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

/// The most bytes a link may have queued for its peer.
pub const MAX_QUEUED: usize = 64 * 1024 * 1024;
/// Lines queued at most: room for every pipe's window of lines and their acks besides calls.
const QUEUE_LINES: usize = 4096;
/// A longer line is written this much at a time, each part the peer takes a
/// sign of life: a slow link may need minutes for the longest, and what the
/// peer is asked meanwhile waits behind it.
const PART: usize = 64 * 1024;

/// The queue is full, or the writer gone: the peer stopped reading, and
/// the link's user closes it.
#[derive(Debug)]
pub struct Full;

/// Lines for one writer thread, the only one that touches the stream.
pub struct Writer {
    queue: SyncSender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    /// When the writer started the part still under way.
    writing_since: Arc<Mutex<Option<Instant>>>,
    /// When the peer last said anything, or took a part of a long line.
    alive: Arc<Mutex<Instant>>,
}

impl Writer {
    /// Starts the writer thread on `out`; `failed` runs once if a write fails.
    pub fn spawn<W: Write + Send + 'static>(
        mut out: W,
        failed: impl FnOnce() + Send + 'static,
    ) -> Self {
        let (queue, lines) = mpsc::sync_channel::<Vec<u8>>(QUEUE_LINES);
        let queued = Arc::new(AtomicUsize::new(0));
        let writing_since = Arc::new(Mutex::new(None));
        let alive = Arc::new(Mutex::new(Instant::now()));
        {
            let (queued, writing_since) = (queued.clone(), writing_since.clone());
            let alive = alive.clone();
            vendetta_instance::spawn(move || {
                for line in lines {
                    let written = line
                        .chunks(PART)
                        .try_for_each(|part| {
                            *writing_since.lock().unwrap() = Some(Instant::now());
                            out.write_all(part)?;
                            if line.len() > PART {
                                *alive.lock().unwrap() = Instant::now();
                            }
                            Ok(())
                        })
                        .and_then(|()| out.flush());
                    *writing_since.lock().unwrap() = None;
                    queued.fetch_sub(line.len(), Ordering::AcqRel);
                    if written.is_err() {
                        failed();
                        return;
                    }
                }
            });
        }
        Self {
            queue,
            queued,
            writing_since,
            alive,
        }
    }

    /// Queues one line, its newline added. A peer that stops reading backs
    /// the queue up past [`MAX_QUEUED`], which is [`Full`] rather than a wait.
    pub fn send(&self, mut line: Vec<u8>) -> Result<(), Full> {
        line.push(b'\n');
        let size = line.len();
        if self.queued.fetch_add(size, Ordering::AcqRel) + size > MAX_QUEUED {
            self.queued.fetch_sub(size, Ordering::AcqRel);
            return Err(Full);
        }
        self.queue.try_send(line).map_err(|_| {
            self.queued.fetch_sub(size, Ordering::AcqRel);
            Full
        })
    }

    /// The peer said something.
    pub fn heard(&self) {
        *self.alive.lock().unwrap() = Instant::now();
    }

    /// Whether the peer has taken nothing of a line under way for `write`, or
    /// given no sign of life for `silence`.
    pub fn stalled(&self, write: Duration, silence: Duration) -> bool {
        let writing = self
            .writing_since
            .lock()
            .unwrap()
            .is_some_and(|since| since.elapsed() > write);
        writing || self.alive.lock().unwrap().elapsed() > silence
    }
}

/// When to link again after a link failed: at once first, then waits that
/// double from [`BACKOFF_FIRST`] up to [`BACKOFF_MOST`], both in a test's
/// scaled time ([`vendetta_instance::time_scale`]).
#[derive(Clone, Debug)]
pub struct Backoff {
    at: Instant,
    wait: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            at: Instant::now(),
            wait: scaled(BACKOFF_FIRST),
        }
    }
}

/// `real` in the instance's time: shorter only in a test that scales it.
fn scaled(real: Duration) -> Duration {
    let scale = vendetta_instance::time_scale();
    if scale >= 1.0 {
        return real;
    }
    real.mul_f64(scale.max(0.0))
        .max(Duration::from_millis(20).min(real))
}

impl Backoff {
    pub fn ready(&self) -> bool {
        Instant::now() >= self.at
    }

    pub fn failed(&mut self) {
        self.at = Instant::now() + self.wait;
        self.wait = (self.wait * 2).min(scaled(BACKOFF_MOST));
    }

    /// A failure retrying soon cannot mend, such as a peer of another
    /// protocol: the longest wait, at once.
    pub fn hold(&mut self) {
        self.at = Instant::now() + scaled(BACKOFF_MOST);
        self.wait = scaled(BACKOFF_MOST);
    }

    /// Linked, or asked to link now: the next failure waits the least again.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The wait the next failure starts.
    pub fn wait(&self) -> Duration {
        self.wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, os::unix::net::UnixStream};

    #[test]
    fn a_peer_that_stops_reading_never_blocks_a_caller() {
        let (near, far) = UnixStream::pair().unwrap();
        let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let failed = failed.clone();
            Writer::spawn(near, move || failed.store(true, Ordering::Release))
        };
        assert!(!writer.stalled(Duration::from_secs(60), Duration::from_secs(60)));
        // Far more than the socket holds: the thread blocks, callers do not.
        let started = Instant::now();
        let line = vec![b'x'; 1 << 20];
        let mut sent = 0;
        while writer.send(line.clone()).is_ok() {
            sent += 1;
        }
        assert!(sent >= MAX_QUEUED / line.len() - 1, "{sent}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "a send blocked"
        );
        // The blocked write reads stalled once it has taken longer than asked.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !writer.stalled(Duration::from_millis(100), Duration::from_secs(60)) {
            assert!(
                Instant::now() < deadline,
                "a blocked write never read stalled"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(writer.stalled(Duration::from_secs(60), Duration::from_millis(100)));
        writer.heard();
        assert!(!writer.stalled(Duration::from_secs(60), Duration::from_millis(100)));
        // Reading again drains it in order; a peer gone fails the writer.
        let mut far = far;
        let mut first = vec![0; line.len() + 1];
        far.read_exact(&mut first).unwrap();
        assert_eq!(first.last(), Some(&b'\n'));
        drop(far);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !failed.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "the writer never failed");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The longest line takes a slow link longer than one part, or a ping's
    /// answer, may: past that time in the same line, each part taken counts.
    #[test]
    fn a_long_line_a_slow_peer_keeps_taking_is_no_stall() {
        let (near, mut far) = UnixStream::pair().unwrap();
        let writer = Writer::spawn(near, || {});
        writer.send(vec![b'x'; 100 * PART]).unwrap();
        let (limit, long) = (Duration::from_millis(200), Duration::from_secs(60));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !(writer.stalled(limit, long) && writer.stalled(long, limit)) {
            assert!(
                Instant::now() < deadline,
                "nothing taken never read stalled"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        // Well before its end, whose last parts the socket holds.
        let mut part = vec![0; PART];
        let goes_on = (0..80).any(|_| {
            far.read_exact(&mut part).unwrap();
            !writer.stalled(limit, limit)
        });
        assert!(goes_on, "a peer that takes the line reads stalled");
    }

    #[test]
    fn backoff_doubles_to_its_most_and_resets() {
        let mut backoff = Backoff::default();
        assert!(backoff.ready());
        let mut waits = Vec::new();
        for _ in 0..7 {
            waits.push(backoff.wait().as_secs());
            backoff.failed();
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30]);
        assert!(!backoff.ready());
        backoff.reset();
        assert!(backoff.ready() && backoff.wait() == BACKOFF_FIRST);
        backoff.hold();
        assert!(!backoff.ready() && backoff.wait() == BACKOFF_MOST);
    }
}
