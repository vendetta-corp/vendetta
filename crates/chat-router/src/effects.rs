//! When the router's state reaches disk. `Router::save` only marks it
//! changed; `Router::commit` writes it, once, before the next effect and at
//! each tick's start and end. An effect is anything another party sees: a
//! transport change (send, edit, rename, create, delete) or a worker call
//! that is not a read. So every effect finds all it depends on on disk, a
//! crash between that write and the effect leaves an intent that is never
//! replayed, and the saves between two effects cost one write.
//!
//! A send or a rename goes through `Router::delivery`, which also writes its
//! result as soon as it is saved: a crash leaves no more of them uncertain
//! than writing after each did, at one write more for each.
//!
//! Where what the transport shows lives in memory (the app's,
//! `Capabilities::shows_from_memory`), those writes are in place at once but
//! synced on a thread of their own (`writes.rs`): a reply never waits on an
//! fsync, a killed plugin loses nothing, and one repeated after the system
//! went down is shown again from memory. An effect on the worker
//! (`Router::call` and the other worker calls that change something) commits
//! synced, after every sync before it, so a prompt or a deletion is never
//! repeated.
//!
//! Reach any other effect through `Router::effect`, which commits first. Where that
//! borrow does not fit, `commit()` and then `unrecorded()`, with no save
//! between them. `unrecorded()` alone is only for this process's own
//! bookkeeping and live views the next tick redraws (tools, subagents, the
//! progress strip). `Router::call` commits before any method
//! `is_observation` does not name.

use crate::Transport;

pub struct Effects(Box<dyn Transport>);

impl Effects {
    pub(crate) fn new(transport: Box<dyn Transport>) -> Self {
        Self(transport)
    }

    /// The transport without a commit: for this process's own bookkeeping
    /// (quiet and alerting toggles, the tick's start, the inbox), live views
    /// with no receipt, or an effect right after the caller's own `commit()`.
    pub fn unrecorded(&mut self) -> &mut dyn Transport {
        &mut *self.0
    }
}

impl std::ops::Deref for Effects {
    type Target = dyn Transport;

    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}
