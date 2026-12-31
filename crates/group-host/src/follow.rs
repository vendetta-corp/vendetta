//! When a member is looked at again: at once when what its worker lists of it changed, then after
//! the rests its worker counts, then rarely while something is still to come of it. A call that got
//! no answer is made again after a pause that doubles. A member nothing is asked of has no timer.

use serde_json::Value;
use std::time::{Duration, Instant};
use vendetta_protocol::timer;

/// After a look that something set off. A worker counts how long an agent rests from the first time
/// it is asked: 10 s until a turn without a reply is over, 60 s until a prompt may be lost.
const AGAIN: [Duration; 2] = [Duration::from_secs(11), Duration::from_secs(61)];
/// Nothing was heard: should a change have been missed.
const RARELY: Duration = Duration::from_secs(10 * 60);
/// After a call without an answer, or a failure of the keeper's own.
const PAUSE: Duration = Duration::from_secs(5);
const LONGEST: Duration = Duration::from_secs(5 * 60);

/// What a worker lists of an agent, as far as a turn of it can depend on that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    process: String,
    state: String,
    asks: bool,
    resets_ms: Option<i64>,
    compacts: bool,
    background: bool,
}

impl Seen {
    pub fn of(agent: &Value) -> Self {
        let text = |field: &str| agent[field].as_str().unwrap_or_default().to_owned();
        Self {
            process: text("process_key"),
            state: text("state"),
            asks: agent["question_pending"] == true,
            resets_ms: agent["limit_resets_ms"].as_i64(),
            compacts: !agent["compacting_ms"].is_null(),
            background: agent["background"].is_object(),
        }
    }

    /// Whether a turn of its runs: what it writes meanwhile ends nothing.
    pub fn works(&self) -> bool {
        self.state == "running" && !self.background && !self.asks
    }
}

/// A pause that doubles for as long as nothing goes well.
#[derive(Debug, Default)]
pub(crate) struct Retry(Option<Duration>);

impl Retry {
    pub fn after(&mut self, now: Instant) -> Instant {
        let pause = match self.0 {
            None => timer("GROUP_RETRY", PAUSE),
            Some(before) => (before * 2).min(LONGEST),
        };
        self.0 = Some(pause);
        now + pause
    }

    pub fn went_well(&mut self) {
        self.0 = None;
    }

    pub fn is_on(&self) -> bool {
        self.0.is_some()
    }
}

/// One member as it is followed.
#[derive(Debug, Default)]
pub(crate) struct Follow {
    pub next: Option<Instant>,
    looks: usize,
    retry: Retry,
}

impl Follow {
    /// Something may have changed: it is looked at now.
    pub fn wake(&mut self, now: Instant) {
        self.looks = 0;
        self.retry.went_well();
        self.next = Some(now);
    }

    /// It was looked at, or something was asked of it anew.
    pub fn looked(&mut self, now: Instant) {
        let rest = match AGAIN.get(self.looks) {
            Some(rest) => timer("GROUP_AGAIN", *rest),
            None => timer("GROUP_RARELY", RARELY),
        };
        self.looks += 1;
        self.next = Some(now + rest);
    }

    /// A call of its got an answer or none.
    pub fn answered(&mut self, any: bool, now: Instant) {
        if any {
            self.retry.went_well();
        } else {
            self.next = Some(self.retry.after(now));
        }
    }

    /// Whether something is still to come of what was asked of it, and whether more may come of a
    /// turn that is over: that is looked for when its listing changes, or after a call that failed.
    pub fn stands(&mut self, waits: bool, follows: bool, now: Instant) {
        if waits && self.next.is_none() {
            self.looks = 0;
            self.looked(now);
        }
        let due = self.next.is_some_and(|next| next <= now);
        if !waits && !due && !(follows && self.retry.is_on()) {
            self.next = None;
        }
    }
}
