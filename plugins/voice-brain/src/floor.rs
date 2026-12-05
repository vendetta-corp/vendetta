//! What the brain wants to say unprompted, waiting for the floor: a newer
//! item replaces an unheard one of its kind, `finished` replaces unheard
//! progress, and progress waits while the owner spoke in the last 10 s.

use std::time::{Duration, Instant};

/// How long after the owner spoke progress waits.
pub(crate) const OWNER_QUIET: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    /// The rest of an answer the turn bound cut, spoken as it was written.
    Continue(String),
    /// `ACTION: WHY`.
    Failed(String),
    /// The call moved to another agent: one short line about it.
    Focus,
    Question,
    Finished,
    Progress,
}

impl Item {
    /// Which goes first: a cut answer, then a failure, then the agent's news.
    fn rank(&self) -> u8 {
        match self {
            Item::Continue(_) => 0,
            Item::Failed(_) => 1,
            Item::Focus => 2,
            Item::Question => 3,
            Item::Finished => 4,
            Item::Progress => 5,
        }
    }

    fn kind(&self) -> u8 {
        self.rank()
    }

    /// The `[floor]` line's reason.
    pub(crate) fn reason(&self) -> String {
        match self {
            Item::Continue(_) => "continue".into(),
            Item::Failed(why) => format!("failed {why}"),
            Item::Focus => "focus".into(),
            Item::Question => "question".into(),
            Item::Finished => "finished".into(),
            Item::Progress => "progress".into(),
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Floor {
    items: Vec<Item>,
}

impl Floor {
    pub(crate) fn push(&mut self, item: Item) {
        let kind = item.kind();
        if item == Item::Finished {
            self.items.retain(|waiting| *waiting != Item::Progress);
        }
        if item == Item::Progress && self.items.contains(&Item::Finished) {
            return;
        }
        self.items.retain(|waiting| waiting.kind() != kind);
        self.items.push(item);
    }

    /// Whether the floor is worth asking for now.
    pub(crate) fn wants(&self, owner_spoke: Option<Instant>, now: Instant) -> bool {
        let quiet = owner_spoke.is_none_or(|spoke| now.duration_since(spoke) >= OWNER_QUIET);
        self.items
            .iter()
            .any(|item| *item != Item::Progress || quiet)
    }

    /// Whether the next floor goes on with a cut answer.
    pub(crate) fn continues(&self) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item, Item::Continue(_)))
    }

    /// The item a floor turn speaks.
    pub(crate) fn take(&mut self, owner_spoke: Option<Instant>, now: Instant) -> Option<Item> {
        let quiet = owner_spoke.is_none_or(|spoke| now.duration_since(spoke) >= OWNER_QUIET);
        let at = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| **item != Item::Progress || quiet)
            .min_by_key(|(_, item)| item.rank())?
            .0;
        Some(self.items.remove(at))
    }

    /// Anything waiting about the agent is moot once the call moves on.
    pub(crate) fn refocus(&mut self) {
        self.items
            .retain(|item| matches!(item, Item::Continue(_) | Item::Failed(_)));
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_item_replaces_an_unheard_one_of_its_kind() {
        let mut floor = Floor::default();
        floor.push(Item::Failed("send: one".into()));
        floor.push(Item::Failed("stop: two".into()));
        floor.push(Item::Question);
        floor.push(Item::Question);
        let now = Instant::now();
        assert_eq!(
            floor.take(None, now),
            Some(Item::Failed("stop: two".into()))
        );
        assert_eq!(floor.take(None, now), Some(Item::Question));
        assert_eq!(floor.take(None, now), None);
    }

    #[test]
    fn finished_replaces_unheard_progress_and_progress_waits_for_a_quiet_owner() {
        let mut floor = Floor::default();
        floor.push(Item::Progress);
        floor.push(Item::Finished);
        floor.push(Item::Progress);
        let now = Instant::now();
        assert_eq!(floor.take(None, now), Some(Item::Finished));
        assert!(floor.is_empty());
        floor.push(Item::Progress);
        let spoke = Some(now);
        assert!(!floor.wants(spoke, now + Duration::from_secs(9)));
        assert_eq!(floor.take(spoke, now + Duration::from_secs(9)), None);
        assert!(floor.wants(spoke, now + OWNER_QUIET));
        assert_eq!(floor.take(spoke, now + OWNER_QUIET), Some(Item::Progress));
    }

    #[test]
    fn a_cut_answer_goes_first_and_survives_a_focus_change() {
        let mut floor = Floor::default();
        floor.push(Item::Finished);
        floor.push(Item::Question);
        assert!(!floor.continues());
        floor.push(Item::Continue("rest".into()));
        assert!(floor.continues());
        floor.refocus();
        assert_eq!(
            floor.take(None, Instant::now()),
            Some(Item::Continue("rest".into()))
        );
        assert!(floor.is_empty());
        assert_eq!(
            Item::Failed("send: busy".into()).reason(),
            "failed send: busy"
        );
    }
}
