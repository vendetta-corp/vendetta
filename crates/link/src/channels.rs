//! Channel numbers on one end: those it opens, from its own range, and
//! those the peer opened into it. What runs on a channel is the user's.

use crate::{MAX_CHANNELS, Side};
use anyhow::{Result, ensure};
use std::{collections::BTreeSet, sync::Mutex};

pub struct Channels {
    side: Side,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The next offset never used; offset 0 is the dialer's [`crate::EVENTS`],
    /// opened by name, and the listener's is unused, so each end opens the same.
    next: u32,
    /// Own numbers the peer closed, to open again before new ones.
    spare: Vec<u32>,
    /// The peer's channels open into this end.
    theirs: BTreeSet<u32>,
}

impl Channels {
    pub fn new(side: Side) -> Self {
        Self {
            side,
            state: Mutex::new(State {
                next: 1,
                ..State::default()
            }),
        }
    }

    pub fn side(&self) -> Side {
        self.side
    }

    /// Whether this end opened `c`.
    pub fn ours(&self, c: u32) -> bool {
        self.side.owns(c)
    }

    /// A number for a channel this end opens: a spare one, else a new one;
    /// `None` when every one of [`MAX_CHANNELS`] is in use.
    pub fn allocate(&self) -> Option<u32> {
        let mut state = self.state.lock().unwrap();
        if let Some(c) = state.spare.pop() {
            return Some(c);
        }
        if state.next >= MAX_CHANNELS {
            return None;
        }
        let c = self.side.number(state.next);
        state.next += 1;
        Some(c)
    }

    /// An own channel ended: its number may be opened again.
    pub fn reuse(&self, c: u32) {
        let mut state = self.state.lock().unwrap();
        let allocated = self.side.owns(c) && c != self.side.number(0) && {
            let offset = c - self.side.number(0);
            offset < state.next
        };
        if allocated && !state.spare.contains(&c) {
            state.spare.push(c);
        }
    }

    /// The peer opens `c` into this end: refused when the number is this
    /// end's, already open, or the peer has all it may.
    pub fn accept(&self, c: u32) -> Result<()> {
        ensure!(!self.side.owns(c), "Channel {c} is not the peer's to open");
        let mut state = self.state.lock().unwrap();
        ensure!(
            !state.theirs.contains(&c) && state.theirs.len() < MAX_CHANNELS as usize,
            "Channel in use or too many channels"
        );
        state.theirs.insert(c);
        Ok(())
    }

    /// The peer's channel `c` ended; false when it was not open.
    pub fn ended(&self, c: u32) -> bool {
        self.state.lock().unwrap().theirs.remove(&c)
    }

    /// The link ended: no channel of the peer's is open.
    pub fn clear(&self) {
        self.state.lock().unwrap().theirs.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EVENTS;

    #[test]
    fn each_end_opens_its_own_and_accepts_the_others() {
        let (dialer, listener) = (Channels::new(Side::Dialer), Channels::new(Side::Listener));
        // Both open at once; neither's numbers collide with the other's.
        let mine: Vec<u32> = std::iter::from_fn(|| dialer.allocate()).collect();
        let theirs: Vec<u32> = std::iter::from_fn(|| listener.allocate()).collect();
        assert_eq!(mine.len(), MAX_CHANNELS as usize - 1);
        assert_eq!(theirs.len(), MAX_CHANNELS as usize - 1);
        assert!(
            !mine.contains(&EVENTS),
            "the events channel is opened by name"
        );
        for c in &mine {
            assert!(!theirs.contains(c));
            listener.accept(*c).unwrap();
            assert!(dialer.ours(*c) && !listener.ours(*c));
        }
        listener.accept(EVENTS).unwrap();
        for c in &theirs {
            dialer.accept(*c).unwrap();
        }
        // Full: the peer gets no more, and its own numbers are refused.
        assert!(listener.accept(Side::Dialer.number(99)).is_err());
        assert!(dialer.accept(mine[0]).is_err());
        assert!(listener.accept(theirs[0]).is_err());
        assert!(listener.ended(mine[0]));
        assert!(!listener.ended(mine[0]));
        listener.accept(mine[0]).unwrap();
        assert!(listener.accept(mine[0]).is_err(), "open twice");
        listener.clear();
        listener.accept(mine[1]).unwrap();
    }

    #[test]
    fn numbers_the_peer_closed_open_again_before_new_ones() {
        let channels = Channels::new(Side::Dialer);
        let first = channels.allocate().unwrap();
        let second = channels.allocate().unwrap();
        channels.reuse(first);
        channels.reuse(first);
        // Not its own, the events channel, or never opened: kept out.
        channels.reuse(Side::Listener.number(1));
        channels.reuse(EVENTS);
        channels.reuse(10);
        assert_eq!(channels.allocate(), Some(first));
        assert_eq!(channels.allocate(), Some(second + 1));
        while channels.allocate().is_some() {}
        assert_eq!(channels.allocate(), None);
        channels.reuse(second);
        assert_eq!(channels.allocate(), Some(second));
    }
}
