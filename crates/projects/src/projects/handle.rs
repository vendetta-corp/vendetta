//! What projects and schedules call on the worker's control handle, beyond
//! agents' ([`vendetta_agents::agents::handle`]).

use anyhow::Result;
use serde_json::Value;
use std::sync::{Arc, OnceLock};
use vendetta_agents::agents::handle::Open;
use vendetta_agents::terminals::terminal::Terminals;

/// What projects and schedules call on a control handle.
pub trait Handle: vendetta_agents::agents::handle::Handle {
    fn close_idle_declared(
        &mut self,
        id: &str,
        activity_key: &str,
    ) -> Result<vendetta_protocol::rpc::agents::ClosedIdle>;
    fn create_for(&mut self, manager: &str, arguments: Value) -> Result<Value>;
    fn schedule_agents(&mut self) -> Result<Value>;
    fn schedule_agents_launching(&mut self, launched: Option<(&str, &str)>) -> Result<Value>;
}

type Opener = Box<dyn Fn(Arc<Terminals>, Open) -> Box<dyn Handle> + Send + Sync>;

static OPENER: OnceLock<Opener> = OnceLock::new();

/// How handles open: the control registers it before any area opens one. A
/// second registration panics.
pub fn install(opener: Opener) {
    assert!(
        OPENER.set(opener).is_ok(),
        "projects's control handles are installed once"
    );
}

/// A new control handle on `terminals`.
pub fn open(terminals: Arc<Terminals>, open: Open) -> Box<dyn Handle> {
    OPENER
        .get()
        .expect("control handles are installed at startup")(terminals, open)
}
