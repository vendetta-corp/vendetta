//! The activity feed: the newest [`ACTIVITY_ENTRIES`] things agents did, in
//! memory only, numbered from 1 in each worker.

use std::collections::VecDeque;
use vendetta_protocol::rpc::activity::{ACTIVITY_ENTRIES, Activity, ActivityEntry};

pub(crate) struct Ring {
    entries: VecDeque<ActivityEntry>,
    seq: u64,
    began_ms: i64,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            seq: 0,
            began_ms: chrono::Utc::now().timestamp_millis(),
        }
    }
}

impl Ring {
    /// Numbers and keeps `entry`, dropping the oldest past the limit; its number.
    pub(crate) fn push(&mut self, mut entry: ActivityEntry) -> u64 {
        self.seq += 1;
        entry.seq = self.seq;
        self.entries.push_back(entry);
        while self.entries.len() > ACTIVITY_ENTRIES {
            self.entries.pop_front();
        }
        self.seq
    }

    /// The entries after `after`; `lost` when some after it are gone, or
    /// when `after` is past the newest, as from an earlier worker.
    pub(crate) fn after(&self, after: u64) -> Activity {
        let oldest = self.entries.front().map_or(self.seq + 1, |entry| entry.seq);
        let lost = after > self.seq || after + 1 < oldest;
        let from = if after > self.seq { 0 } else { after };
        Activity {
            events: self
                .entries
                .iter()
                .filter(|entry| entry.seq > from)
                .cloned()
                .collect(),
            lost,
            seq: self.seq,
            began_ms: self.began_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_after_and_reports_lost_entries() {
        let mut ring = Ring::default();
        let empty = ring.after(0);
        assert!(empty.events.is_empty() && !empty.lost && empty.seq == 0);
        // A caller from an earlier worker starts over.
        assert!(ring.after(7).lost);
        for _ in 0..ACTIVITY_ENTRIES + 3 {
            ring.push(ActivityEntry::default());
        }
        let all = ring.after(0);
        assert!(all.lost);
        assert_eq!(all.events.len(), ACTIVITY_ENTRIES);
        assert_eq!(all.events[0].seq, 4);
        let exact = ring.after(3);
        assert!(!exact.lost);
        assert_eq!(exact.events.len(), ACTIVITY_ENTRIES);
        let newest = ring.after(ring.seq - 1);
        assert_eq!(
            (newest.events.len(), newest.seq, newest.lost),
            (1, ring.seq, false)
        );
        let restarted = ring.after(ring.seq + 1);
        assert!(restarted.lost);
        assert_eq!(restarted.events.len(), ACTIVITY_ENTRIES);
    }
}
