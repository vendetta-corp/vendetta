//! Connections to a plugin's socket kept open between calls: a call takes one
//! that is still sound, or the caller connects; a call answered whole gives it
//! back. Connecting per call cost a connect, a peer check, a `/proc` read and
//! a thread in the plugin each time.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    os::unix::net::UnixStream,
    sync::Mutex,
    time::{Duration, Instant},
};

/// The idle connections to one socket.
#[derive(Debug)]
pub struct Idle {
    streams: Mutex<Vec<(UnixStream, Instant)>>,
    /// The most kept at once.
    most: usize,
    /// How long one is kept unused: well inside any idle limit of the server's.
    keep: Duration,
}

impl Idle {
    /// At most `most` connections, each kept `keep` unused.
    pub const fn new(most: usize, keep: Duration) -> Self {
        Self {
            streams: Mutex::new(Vec::new()),
            most,
            keep,
        }
    }

    /// The newest kept connection the server has neither closed nor written
    /// to unasked; older ones go.
    pub fn take(&self) -> Option<UnixStream> {
        let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        streams.retain(|(_, since)| since.elapsed() < self.keep);
        while let Some((stream, _)) = streams.pop() {
            if quiet(&stream) {
                return Some(stream);
            }
        }
        None
    }

    /// `stream`, after a call it answered whole, kept for the next.
    pub fn give(&self, stream: UnixStream) {
        let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        if streams.len() < self.most {
            streams.push((stream, Instant::now()));
        }
    }

    /// Whether any kept connection is still sound, leaving each kept as long
    /// as it was: asking does not keep one longer.
    pub fn any_sound(&self) -> bool {
        let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        streams.retain(|(stream, since)| since.elapsed() < self.keep && quiet(stream));
        !streams.is_empty()
    }

    /// How many are kept now.
    pub fn len(&self) -> usize {
        self.streams.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A write failed because the other end had closed: it read nothing of it,
/// so the call may go again on a new connection. A write that timed out may
/// have been read in part, so it is not one.
pub fn closed_by_peer(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::NotConnected
    )
}

/// Whether the other end has closed the connection, or its process ended.
pub fn closed(stream: &UnixStream) -> bool {
    let mut fds = [PollFd::new(stream, PollFlags::IN)];
    matches!(poll(&mut fds, Some(&Timespec::default())), Ok(1..))
        && fds[0].revents().contains(PollFlags::HUP)
}

/// Nothing to read and not closed: a connection between calls.
fn quiet(stream: &UnixStream) -> bool {
    let mut fds = [PollFd::new(stream, PollFlags::IN)];
    matches!(poll(&mut fds, Some(&Timespec::default())), Ok(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_kept_connection_is_reused_until_its_peer_closes_or_writes_unasked() {
        let idle = Idle::new(2, Duration::from_secs(30));
        let (ours, theirs) = UnixStream::pair().unwrap();
        idle.give(ours);
        let ours = idle.take().expect("a quiet connection is reused");
        idle.give(ours);
        (&theirs).write_all(b"late\n").unwrap();
        assert!(!closed(&theirs), "unread bytes are no end");
        assert!(idle.take().is_none(), "one with unasked bytes goes");
        assert!(closed(&theirs));
        let (ours, theirs) = UnixStream::pair().unwrap();
        idle.give(ours);
        drop(theirs);
        assert!(idle.take().is_none(), "one its peer closed goes");
    }

    #[test]
    fn at_most_so_many_are_kept_and_none_past_its_time() {
        let idle = Idle::new(1, Duration::from_secs(30));
        let pairs: Vec<_> = (0..2).map(|_| UnixStream::pair().unwrap()).collect();
        for (ours, _) in &pairs {
            idle.give(ours.try_clone().unwrap());
        }
        assert_eq!(idle.len(), 1);
        let stale = Idle::new(1, Duration::ZERO);
        stale.give(pairs[0].0.try_clone().unwrap());
        assert!(stale.take().is_none());
    }

    #[test]
    fn asking_whether_one_is_sound_keeps_it_no_longer() {
        let idle = Idle::new(1, Duration::from_secs(30));
        let (ours, theirs) = UnixStream::pair().unwrap();
        idle.give(ours);
        let stamp = |idle: &Idle| idle.streams.lock().unwrap()[0].1;
        let given = stamp(&idle);
        assert!(idle.any_sound());
        assert_eq!(stamp(&idle), given);
        drop(theirs);
        assert!(!idle.any_sound());
        assert!(idle.is_empty());
        let stale = Idle::new(1, Duration::ZERO);
        let (ours, _theirs) = UnixStream::pair().unwrap();
        stale.give(ours);
        assert!(!stale.any_sound());
    }
}
