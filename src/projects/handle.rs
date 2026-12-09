//! What projects and schedules call on the worker's control handle, beyond
//! people's ([`crate::people::handle`]).

use crate::agents::handle::Open;
use crate::terminals::terminal::Terminals;
use anyhow::Result;
use serde_json::Value;
use std::sync::{Arc, OnceLock};

/// What projects and schedules call on a control handle.
pub(crate) trait Handle: crate::people::handle::Handle {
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

/// How handles open: the control registers it before any area opens one.
pub(crate) fn install(opener: Opener) {
    let _ = OPENER.set(opener);
}

/// A new control handle on `terminals`.
pub(crate) fn open(terminals: Arc<Terminals>, open: Open) -> Box<dyn Handle> {
    OPENER
        .get()
        .expect("control handles are installed at startup")(terminals, open)
}
