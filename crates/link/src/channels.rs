//! Channel numbers on one end: those it opens, from its own range, and
//! those the peer opened into it. What runs on a channel is the user's.

use crate::{MAX_CHANNELS, Side};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

pub struct Channels {
    side: Side,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The next offset never used; offset 0 is the dialer's [`crate::EVENTS`],
    /// opened by name, and the listener's is unused, so each end opens the same.
    next: u32,
    /// Own numbers in use. One is opened again only once its holder let it go
    /// and the peer closed it, in either order: no holder ever meets another's
    /// channel on its number.
    ours: BTreeMap<u32, Own>,
    /// Own numbers in use no longer, to open again before new ones.
    spare: Vec<u32>,
    /// The peer's channels open into this end.
    theirs: BTreeSet<u32>,
}

/// What an own number in use still waits for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Own {
    /// Held and open.
    Open,
    /// The peer closed it; its holder has it still.
    Closed,
    /// Its holder let it go; the peer has not closed it yet.
    LetGo,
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

    /// A number for a channel this end opens, the caller's until it lets it go:
    /// a spare one, else a new one; `None` when every one of [`MAX_CHANNELS`]
    /// is in use.
    pub fn allocate(&self) -> Option<u32> {
        let mut state = self.state.lock().unwrap();
        let c = match state.spare.pop() {
            Some(c) => c,
            None if state.next < MAX_CHANNELS => {
                state.next += 1;
                self.side.number(state.next - 1)
            }
            None => return None,
        };
        state.ours.insert(c, Own::Open);
        Some(c)
    }

    /// The peer closed the own channel `c`.
    pub fn closed(&self, c: u32) {
        self.over(c, Own::Closed, Own::LetGo);
    }

    /// The holder of the own channel `c` uses it no more, and told the peer
    /// to close it unless the peer had.
    pub fn let_go(&self, c: u32) {
        self.over(c, Own::LetGo, Own::Closed);
    }

    /// One of the two that end the own number `c` came: spare after the `other`.
    fn over(&self, c: u32, came: Own, other: Own) {
        let mut state = self.state.lock().unwrap();
        match state.ours.get_mut(&c) {
            Some(own) if *own == Own::Open => *own = came,
            Some(own) if *own == other => {
                state.ours.remove(&c);
                state.spare.push(c);
            }
            // The events channel, or told twice.
            _ => {}
        }
    }

    /// Whether the peer closed the own channel `c` while its holder has it.
    pub fn is_closed(&self, c: u32) -> bool {
        self.state.lock().unwrap().ours.get(&c) == Some(&Own::Closed)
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
    fn a_number_opens_again_once_it_is_closed_and_let_go_before_new_ones() {
        let channels = Channels::new(Side::Dialer);
        let first = channels.allocate().unwrap();
        let second = channels.allocate().unwrap();
        // Closed, and still held.
        channels.closed(first);
        channels.closed(first);
        assert!(channels.is_closed(first) && !channels.is_closed(second));
        assert_eq!(channels.allocate(), Some(second + 1));
        channels.let_go(first);
        channels.let_go(first);
        assert!(!channels.is_closed(first));
        // Let go, and not closed yet.
        channels.let_go(second);
        assert_eq!(channels.allocate(), Some(first));
        assert_eq!(channels.allocate(), Some(second + 2));
        channels.closed(second);
        assert_eq!(channels.allocate(), Some(second));
        // Not its own, the events channel, or never opened: kept out.
        for c in [Side::Listener.number(1), EVENTS, 10] {
            channels.closed(c);
            channels.let_go(c);
            assert!(!channels.is_closed(c));
        }
        assert_eq!(channels.allocate(), Some(second + 3));
        while channels.allocate().is_some() {}
        channels.closed(second);
        assert_eq!(channels.allocate(), None);
        channels.let_go(second);
        assert_eq!(channels.allocate(), Some(second));
    }

    /// Any number of channels, one after another, on a link that stays.
    #[test]
    fn numbers_never_run_out_however_long_the_link_stays() {
        let channels = Channels::new(Side::Listener);
        for turn in 0..10 * MAX_CHANNELS {
            let c = channels.allocate().unwrap();
            if turn % 2 == 0 {
                channels.closed(c);
                channels.let_go(c);
            } else {
                channels.let_go(c);
                channels.closed(c);
            }
        }
    }
}
