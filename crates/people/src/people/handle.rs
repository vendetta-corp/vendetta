//! What people call on the worker's control handle, beyond agents' own
//! ([`crate::agents::handle`]).

use crate::agents::handle::Open;
use crate::terminals::terminal::{Pane, Terminals};
use anyhow::Result;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

/// What people call on a control handle.
pub trait Handle: crate::agents::handle::Handle {
    fn call_local(&mut self, name: &str, arguments: Value) -> Result<Value>;
    /// Runs `read` on one scan, taken now unless one is already in scope.
    fn one_moment(&mut self, read: &mut dyn FnMut(&mut dyn Handle));
    fn agent_caller(&mut self) -> bool;
    fn supervised_caller(&self) -> bool;
    fn worker_caller(&self) -> bool;
    fn carry_out_deletion(&self, plan: &crate::agents::deletion::Deletion) -> Result<()>;
    fn create_manager(&mut self, args: &Value) -> Result<Option<String>>;
    fn creator(&mut self) -> Option<String>;
    fn team_creator(&mut self) -> Option<String>;
    fn tell_new_member(&mut self, manager: &str, key: &str, caller: Option<&str>);
    fn forget_scan(&mut self);
    fn host_panes(&mut self) -> Result<Vec<Pane>>;
    fn scanned_processes(&self) -> Option<Arc<HashMap<u32, (u32, String)>>>;
    fn is_sandboxes_only(&self) -> bool;
    fn origin_for_sandbox(&mut self, claimed: Option<Value>) -> Result<Value>;
    fn speak_for(&mut self, person: Option<crate::agents::prompts::Origin>);
    fn peer_handle(&mut self, target: crate::people::peers::route::Target) -> String;
    fn peer_handles(&self) -> &crate::people::peers::route::Handles;
    fn sandbox_handle(&mut self, target: crate::people::sandboxes::route::Target) -> String;
    fn sandbox_handles(&self) -> &crate::people::sandboxes::route::Handles;
    fn place_attach(&self, cwd: &str, project: &str, command: &[&str]) -> Result<()>;
    fn read_by_manager_routed(
        &mut self,
        member: &mut dyn FnMut(&[Value]) -> Option<String>,
        anchors: Vec<String>,
    );
    fn require_not_agent(&self, name: &str) -> Result<()>;
    fn require_owner(&self, name: &str) -> Result<()>;
    fn require_owner_or_worker(&self, name: &str) -> Result<()>;
    fn server_key(&self) -> Result<String>;
}

/// [`Handle::one_moment`] with an answer.
pub fn one_moment<T>(
    control: &mut (impl Handle + ?Sized),
    read: impl FnOnce(&mut dyn Handle) -> T,
) -> T {
    let mut read = Some(read);
    let mut answer = None;
    control.one_moment(&mut |control| answer = read.take().map(|read| read(control)));
    answer.expect("a read runs once")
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
