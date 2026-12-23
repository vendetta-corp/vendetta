//! What a listing shows of agents besides what its scan found: equal, none of
//! it changed since.

use super::{auto_delete, bindings, kept, mutes, names, teams};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

vendetta_instance::instance_local! {
    /// Bumped by [`changed`].
    static CHANGES: AtomicU64 = AtomicU64::new(0);
}

/// What listings show, and no event or saved value here says at once, changed:
/// a stop under way, a quiet turn, a prompt that waits, a recorded conversation.
pub fn changed() {
    CHANGES.fetch_add(1, Ordering::AcqRel);
}

/// How often [`changed`] ran.
pub(super) fn changes() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

/// Each saved value as its file has it, and the counts of the other changes.
#[derive(Clone)]
pub struct Marks {
    teams: Arc<teams::Teams>,
    mutes: Arc<mutes::Mutes>,
    kept: Arc<kept::Kept>,
    ephemeral: Arc<kept::Kept>,
    names: Arc<names::Names>,
    auto_delete: Result<(Option<std::path::PathBuf>, auto_delete::Stamp), String>,
    declared: u64,
    changes: u64,
}

impl Marks {
    pub fn now() -> Self {
        Self {
            teams: teams::current(),
            mutes: mutes::current(),
            kept: kept::current(),
            ephemeral: kept::EPHEMERAL.current(),
            names: names::current(),
            auto_delete: auto_delete::stamp(),
            declared: bindings::generation(),
            changes: changes(),
        }
    }
}

impl PartialEq for Marks {
    /// A saved value is replaced whole when its file changes.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.teams, &other.teams)
            && Arc::ptr_eq(&self.mutes, &other.mutes)
            && Arc::ptr_eq(&self.kept, &other.kept)
            && Arc::ptr_eq(&self.ephemeral, &other.ephemeral)
            && Arc::ptr_eq(&self.names, &other.names)
            && self.auto_delete == other.auto_delete
            && self.declared == other.declared
            && self.changes == other.changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{relay, stopping};

    #[test]
    fn a_stop_and_a_quiet_turn_change_the_marks_as_they_begin_and_end() {
        let steps: [(&str, &dyn Fn(), bool); 6] = [
            (
                "a stop begins",
                &|| {
                    let pid = std::process::id();
                    let start = vendetta_protocol_rt::process::process_start(pid);
                    stopping::record("own", pid, &start);
                },
                true,
            ),
            ("it ends", &|| stopping::forget("own"), true),
            ("none was under way", &|| stopping::forget("own"), false),
            ("a quiet turn", &|| relay::begin_quiet("m", 1), true),
            ("someone prompts", &|| relay::prompted("m", None), true),
            ("no quiet turn", &|| relay::end_quiet("m"), false),
        ];
        for (what, step, changes_it) in steps {
            let before = changes();
            step();
            assert_eq!(changes() != before, changes_it, "{what}");
        }
    }
}
