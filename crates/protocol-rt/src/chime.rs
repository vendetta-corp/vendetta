//! Wakes a thread for what changed in memory, so that it need not wake to look.

use std::{
    sync::{Condvar, Mutex, PoisonError},
    time::Duration,
};

/// Rung by what changes something, waited on by the one thread that acts on it.
#[derive(Default)]
pub struct Chime {
    rung: Mutex<bool>,
    told: Condvar,
}

impl Chime {
    pub const fn new() -> Self {
        Self {
            rung: Mutex::new(false),
            told: Condvar::new(),
        }
    }

    /// Ends the wait under way, or else the next one.
    pub fn ring(&self) {
        *self.rung.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.told.notify_one();
    }

    /// Waits up to `most` until rung; whether it was.
    pub fn wait(&self, most: Duration) -> bool {
        let rung = self.rung.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut rung, _) = self
            .told
            .wait_timeout_while(rung, most, |rung| !*rung)
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *rung)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_ends_the_wait_under_way_or_the_next_one() {
        let chime = Chime::new();
        let long = Duration::from_secs(60);
        chime.ring();
        chime.ring();
        assert!(chime.wait(long));
        assert!(!chime.wait(Duration::ZERO), "two rings are one");
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| chime.wait(long));
            chime.ring();
            assert!(waiting.join().unwrap());
        });
    }
}
