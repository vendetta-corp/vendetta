//! A link: one byte stream between two ends, carrying JSON lines. Each line
//! is an envelope ([`Line`]): channels, each a sequence of opaque payloads
//! (`frame`), and pipes, each a windowed byte stream ([`pipes`]). Either end
//! opens channels and pipes, numbered in its own range ([`Side`]), so the two
//! never collide. A link's own lines (`Line::Other`) are its user's; this
//! crate never reads a payload or routes by one.
//!
//! Lines: `{"open":{"c":1}}`, `{"frame":{"c":1,"frame":PAYLOAD}}`,
//! `{"close":{"c":1}}` from the end that opened `c`, `{"closed":{"c":1,
//! "error":…}}` from the end that accepted it, `{"pipe":PIPE}`. A channel is
//! closed once, asked or not, and its number is opened again only after that
//! and once its holder let it go ([`Channels`]).

pub mod channels;
pub mod line;
pub mod pipes;
pub mod writer;

pub use channels::Channels;
pub use line::{Line, MAX_LINE, frame_line, read_line};
pub use pipes::{Pipe, Pipes};
pub use writer::{Backoff, Writer};

use std::time::Duration;

/// Channels one end opens, at most, at once.
pub const MAX_CHANNELS: u32 = 64;
/// The event channel, the dialer's first.
pub const EVENTS: u32 = 0;
/// A write to the peer that takes longer closes the link.
pub const WRITE_DEADLINE: Duration = Duration::from_secs(15);
/// A link that reads nothing this long, pings included, is closed.
pub const SILENCE: Duration = Duration::from_secs(30);
/// The first wait before linking again, doubled after each failure up to [`BACKOFF_MOST`].
pub const BACKOFF_FIRST: Duration = Duration::from_secs(1);
pub const BACKOFF_MOST: Duration = Duration::from_secs(30);

/// Which end of a link this is: the dialer started it. Each end numbers the
/// channels and pipes it opens in its own half of `u32`, the dialer's low.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Dialer,
    Listener,
}

impl Side {
    /// How many numbers each end has.
    pub const RANGE: u32 = 1 << 31;

    /// Whether this end opens number `n`.
    pub fn owns(self, n: u32) -> bool {
        (n >= Self::RANGE) == (self == Side::Listener)
    }

    /// This end's `offset`th number.
    pub fn number(self, offset: u32) -> u32 {
        match self {
            Side::Dialer => offset % Self::RANGE,
            Side::Listener => Self::RANGE + offset % Self::RANGE,
        }
    }

    pub fn peer(self) -> Side {
        match self {
            Side::Dialer => Side::Listener,
            Side::Listener => Side::Dialer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ends_number_apart() {
        for offset in [0, 1, 15, Side::RANGE - 1] {
            let (dialer, listener) = (Side::Dialer.number(offset), Side::Listener.number(offset));
            assert!(Side::Dialer.owns(dialer) && !Side::Dialer.owns(listener));
            assert!(Side::Listener.owns(listener) && !Side::Listener.owns(dialer));
        }
        assert_eq!(Side::Dialer.number(0), EVENTS);
        assert_eq!(Side::Dialer.peer(), Side::Listener);
    }
}
