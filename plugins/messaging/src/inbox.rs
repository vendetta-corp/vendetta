//! Core change hints for one router, and the wakeup they share with a
//! blocking transport poll.

use muxscope_protocol::Event;
use std::{
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    generation: u64,
    events: Vec<Event>,
}

#[derive(Default)]
pub(crate) struct Inbox {
    state: Mutex<State>,
    ready: Condvar,
}

impl Inbox {
    pub(crate) fn push(&self, event: Event) {
        let mut state = self.state.lock().unwrap();
        state.events.push(event);
        state.generation += 1;
        self.ready.notify_all();
    }

    /// Wake waiters without an event, e.g. when a background request finishes.
    pub(crate) fn notify(&self) {
        self.state.lock().unwrap().generation += 1;
        self.ready.notify_all();
    }

    pub(crate) fn generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }

    pub(crate) fn has_events(&self) -> bool {
        !self.state.lock().unwrap().events.is_empty()
    }

    pub(crate) fn take(&self) -> Vec<Event> {
        std::mem::take(&mut self.state.lock().unwrap().events)
    }

    /// Wait until the generation moves past `seen` or `timeout` elapses, and
    /// return the current generation.
    pub(crate) fn wait(&self, seen: u64, timeout: Duration) -> u64 {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap();
        while state.generation == seen {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            state = self.ready.wait_timeout(state, remaining).unwrap().0;
        }
        state.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, thread};

    #[test]
    fn waits_end_on_events_or_notifications_and_events_are_taken_once() {
        let inbox = Arc::new(Inbox::default());
        let seen = inbox.generation();
        assert_eq!(inbox.wait(seen, Duration::from_millis(20)), seen);
        let pusher = {
            let inbox = inbox.clone();
            thread::spawn(move || inbox.push(Event::Agents))
        };
        let next = inbox.wait(seen, Duration::from_secs(5));
        pusher.join().unwrap();
        assert_ne!(next, seen);
        assert!(inbox.has_events());
        assert_eq!(inbox.take(), [Event::Agents]);
        assert!(inbox.take().is_empty());
        inbox.notify();
        assert_ne!(inbox.wait(next, Duration::from_secs(5)), next);
        assert!(!inbox.has_events());
    }
}
