//! Requests an app sends and the replies it waits for (docs/app-protocol.md,
//! "Requests"): which only read and go again after a busy refusal, which go
//! once more on the next connection when the last dropped unanswered, what an
//! outcome without a reply says, and when an attachment whose fetch a view gave
//! up on is offered again. The apps keep the waiters and timers. Cases:
//! `fixtures/kit/requests.json`.

use std::collections::{BTreeMap, BTreeSet};

/// Pauses before each new attempt of a read refused as busy: about ten seconds in all.
pub const BUSY_PAUSES_MS: [i64; 5] = [500, 1_000, 2_000, 2_500, 4_000];
/// A request sent while offline.
pub const OFFLINE: &str = "Offline. Nothing was sent.";
/// A request no reply came for in time.
pub const TIMED_OUT: &str = "Vendetta did not reply in time.";
/// A request whose connection dropped before its reply.
pub const DROPPED: &str = "The connection dropped before Vendetta replied.";
/// What Send again says first of a send nothing confirmed, on the server it went to.
pub const AGAIN_ONCE: &str = "The connection dropped before Vendetta confirmed it. Sending it again is safe: if Vendetta already has it, it runs once.";
/// The same of one that may have run, where nobody knows its ID any more (`Message::may_run_twice`).
pub const AGAIN_TWICE: &str =
    "It may have arrived. Check the chat first: sent again, it may run twice.";
/// How long an attachment's fetch waits for its reply.
pub const FETCH_TIMEOUT_MS: i64 = 20_000;

/// Requests that only read, by kind and action: safe to ask again.
pub fn is_read(kind: &str, action: &str) -> bool {
    match kind {
        "agents" => matches!(
            action,
            "history"
                | "conversation"
                | "projects"
                | "options"
                | "project_files"
                | "project_colors"
                | "overview"
                | "info"
                | "commands"
                | "team_choices"
                | "team_updates"
                | "group_people"
        ),
        "schedule" => matches!(action, "list" | "history" | "preview"),
        "task" => action == "list",
        "notes" => action == "people",
        "log" => action != "delete",
        "page" => matches!(action, "open" | "load"),
        // A tool call or background jobs read where they are: busy when too many are being read.
        "tool_detail" | "agent_jobs" => true,
        _ => false,
    }
}

/// Requests that go once more, under the same ID, on the next connection
/// when the last dropped unanswered: Vendetta runs each at most once.
pub fn resent_on_reconnect(kind: &str, action: &str) -> bool {
    kind == "queue" || kind == "agents" && matches!(action, "stop" | "interrupt")
}

/// The pause before a read refused as busy goes again, after `tries`
/// busy refusals before this one; none once the pauses ran out.
pub fn busy_pause(tries: usize) -> Option<i64> {
    BUSY_PAUSES_MS.get(tries).copied()
}

/// Attachments whose fetch a view gave up on: offered again after the
/// first pause, then after four times it, as a failure on a connection that
/// stays up passes; past those, failed until a welcome (a reconnect), when
/// their pauses start over.
#[derive(Clone, Debug)]
pub struct Fetches {
    first_ms: i64,
    unfetched: BTreeSet<String>,
    /// Offers made of each, and whether its pause runs.
    offers: BTreeMap<String, (usize, bool)>,
}

impl Fetches {
    /// `first_ms`: the first pause, 30 s.
    pub fn new(first_ms: i64) -> Self {
        Self {
            first_ms,
            unfetched: BTreeSet::new(),
            offers: BTreeMap::new(),
        }
    }

    /// A view gave up on `id`: the pause before it is offered again, or none
    /// when one runs already or both were used.
    pub fn gave_up(&mut self, id: &str) -> Option<i64> {
        self.unfetched.insert(id.to_owned());
        let (offers, running) = self.offers.entry(id.to_owned()).or_insert((0, false));
        let pause = [self.first_ms, self.first_ms * 4].get(*offers).copied()?;
        if *running {
            return None;
        }
        *offers += 1;
        *running = true;
        Some(pause)
    }

    /// `id`'s pause ended: whether to offer it again.
    pub fn pause_ended(&mut self, id: &str) -> bool {
        if let Some((_, running)) = self.offers.get_mut(id) {
            *running = false;
        }
        self.unfetched.remove(id)
    }

    /// `id` came: nothing more to offer; the app cancels its timer.
    pub fn fetched(&mut self, id: &str) {
        self.unfetched.remove(id);
        self.offers.remove(id);
    }

    /// A welcome: each attachment given up on, to offer again; their pauses
    /// start over (the app cancels their timers).
    pub fn welcome(&mut self) -> Vec<String> {
        let ids: Vec<String> = std::mem::take(&mut self.unfetched).into_iter().collect();
        for id in &ids {
            self.offers.remove(id);
        }
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Fixture {
        reads: Vec<(String, String, bool)>,
        resent: Vec<(String, String, bool)>,
    }

    #[test]
    fn reads_and_resends_are_as_the_fixture_says() {
        let fixture: Fixture =
            serde_json::from_str(include_str!("../../../fixtures/kit/requests.json")).unwrap();
        for (kind, action, read) in fixture.reads {
            assert_eq!(is_read(&kind, &action), read, "{kind} {action}");
        }
        for (kind, action, resent) in fixture.resent {
            assert_eq!(
                resent_on_reconnect(&kind, &action),
                resent,
                "{kind} {action}"
            );
        }
    }

    #[test]
    fn a_busy_read_goes_again_until_the_pauses_run_out() {
        let pauses: Vec<Option<i64>> = (0..6).map(busy_pause).collect();
        assert_eq!(
            pauses,
            [
                Some(500),
                Some(1_000),
                Some(2_000),
                Some(2_500),
                Some(4_000),
                None
            ]
        );
    }

    #[test]
    fn a_given_up_fetch_is_offered_twice_then_after_a_welcome() {
        let mut fetches = Fetches::new(30_000);
        assert_eq!(fetches.gave_up("b"), Some(30_000));
        assert_eq!(fetches.gave_up("b"), None, "its pause runs");
        assert!(fetches.pause_ended("b"));
        assert_eq!(fetches.gave_up("b"), Some(120_000));
        assert!(fetches.pause_ended("b"));
        assert_eq!(fetches.gave_up("b"), None, "both pauses used");
        assert_eq!(fetches.welcome(), ["b"]);
        assert_eq!(
            fetches.gave_up("b"),
            Some(30_000),
            "a welcome starts them over"
        );
        // Fetched meanwhile: its pause ends with nothing to offer.
        assert_eq!(fetches.gave_up("c"), Some(30_000));
        assert_eq!(fetches.welcome(), ["b", "c"]);
        assert!(!fetches.pause_ended("c"));
        assert_eq!(fetches.gave_up("d"), Some(30_000));
        fetches.fetched("d");
        assert!(!fetches.pause_ended("d"));
        assert!(fetches.welcome().is_empty());
    }
}
