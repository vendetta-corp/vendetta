//! Going on by itself with a turn that a passing fault of the provider's cut off: a few times, each
//! later than the one before.

use std::time::{Duration, Instant};

/// What the agent is told then.
pub const CONTINUE: &str = "Your previous response was cut off by a temporary API error. Continue where you left off, without repeating work you already finished.";

/// How long after each fault in a row, as `integrations/hooks/continuation.js` of Claude's harness
/// has it for its terminals.
const DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(120),
];

fn delay(at: usize) -> Option<Duration> {
    let delay = *DELAYS.get(at)?;
    Some(vendetta_protocol::timer("CONTINUE", delay))
}

/// The faults in a row, and when the agent is told to go on.
#[derive(Default)]
pub struct Again {
    tried: usize,
    at: Option<Instant>,
}

impl Again {
    /// A passing fault ended the turn. Whether the agent is to go on: no more once it failed
    /// [`DELAYS`] times.
    pub fn failed(&mut self, now: Instant) -> bool {
        self.at = delay(self.tried).map(|delay| now + delay);
        self.tried = match self.at {
            Some(_) => self.tried + 1,
            None => 0,
        };
        self.at.is_some()
    }

    /// It went well, failed for good, or the owner took over.
    pub fn over(&mut self) {
        *self = Self::default();
    }

    /// A turn begins.
    pub fn begins(&mut self) {
        self.at = None;
    }

    /// Whether [`CONTINUE`] is to be sent now; `ready`: the agent takes it. One that does not is
    /// left alone. None before it is time.
    pub fn tick(&mut self, now: Instant, ready: bool) -> Option<bool> {
        self.at.take_if(|at| now >= *at)?;
        if !ready {
            self.over();
        }
        Some(ready)
    }

    pub fn due(&self) -> Option<Instant> {
        self.at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_on_three_times_and_not_where_the_agent_takes_nothing() {
        let (mut again, start) = (Again::default(), Instant::now());
        for delay in DELAYS {
            assert!(again.failed(start));
            assert_eq!(again.tick(start, true), None);
            assert_eq!(again.tick(start + delay, true), Some(true));
            assert_eq!(again.due(), None);
        }
        assert!(!again.failed(start));
        assert!(again.failed(start));
        assert_eq!(again.tick(start + DELAYS[0], false), Some(false));
        assert!(again.failed(start));
        assert_eq!(again.due(), Some(start + DELAYS[0]));
        again.over();
        assert_eq!(again.due(), None);
    }
}
