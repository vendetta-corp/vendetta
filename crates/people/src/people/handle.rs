//! What people call on the worker's control handle, beyond agents' own
//! ([`vendetta_agents::agents::handle`]).

use anyhow::Result;
use serde_json::Value;
use std::sync::{Arc, OnceLock};
use vendetta_agents::agents::handle::Open;
use vendetta_agents::terminals::terminal::Terminals;

/// What people's areas share of a control handle: the caller's standing,
/// and calls on this host alone. The sandbox and peer routes ask more
/// (`people::sandboxes::route::Handle`, `people::peers::route::Handle`).
pub trait Handle: vendetta_agents::agents::handle::Handle {
    fn call_local(&mut self, name: &str, arguments: Value) -> Result<Value>;
    fn origin_for_sandbox(&mut self, claimed: Option<Value>) -> Result<Value>;
    /// Who a shared agent's prompts are from, for a peer's calls.
    fn speak_for(&mut self, person: Option<vendetta_agents::agents::prompts::Origin>);
    fn require_not_agent(&self, name: &str) -> Result<()>;
    fn require_owner(&self, name: &str) -> Result<()>;
    fn require_owner_or_worker(&self, name: &str) -> Result<()>;
    fn server_key(&self) -> Result<String>;
}

type Opener = Box<dyn Fn(Arc<Terminals>, Open) -> Box<dyn Handle> + Send + Sync>;

static OPENER: OnceLock<Opener> = OnceLock::new();

/// How handles open: the control registers it before any area opens one. A
/// second registration panics.
pub fn install(opener: Opener) {
    assert!(
        OPENER.set(opener).is_ok(),
        "people's control handles are installed once"
    );
}

/// A new control handle on `terminals`.
pub fn open(terminals: Arc<Terminals>, open: Open) -> Box<dyn Handle> {
    OPENER
        .get()
        .expect("control handles are installed at startup")(terminals, open)
}
