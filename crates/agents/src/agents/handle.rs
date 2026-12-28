//! What agents call on the worker's control handle (`control::methods::Control`,
//! docs/dev/agents.md), which registers how one opens ([`install`]).

use crate::terminals::terminal::Terminals;
use anyhow::Result;
use serde_json::Value;
use std::{
    any::Any,
    sync::{Arc, Condvar, Mutex, OnceLock},
};
use vendetta_protocol::prompt_lines::Own;
use vendetta_protocol::rpc::agents::Restarted;

/// A listing as the control server publishes it: its agents.
pub type Listing = Arc<Vec<Value>>;

/// Shared scan cache and single-flight state across one worker's connections.
#[derive(Default)]
pub struct SharedScanState {
    pub latest: Option<Arc<dyn Any + Send + Sync>>,
    pub in_flight: bool,
}

/// The newest scan any of one worker's connections took, which the control
/// keeps; areas only hand it on to the handles they open.
#[derive(Clone, Default)]
pub struct SharedScan(pub Arc<(Mutex<SharedScanState>, Condvar)>);

/// How a handle opens: on which terminals, and which of the control's
/// limits it keeps.
#[derive(Default)]
pub struct Open {
    /// To the host's own agents only.
    pub local_only: bool,
    /// Never to a peer's.
    pub without_peers: bool,
    /// Listings leave out this host's own agents, conversations, and panes.
    pub sandboxes_only: bool,
    /// The manager relay: its prompts leave a quiet turn quiet.
    pub for_relay: bool,
    /// Who the owner is, when not the caller's own.
    pub owner: Option<crate::agents::owner::Owner>,
    /// Takes and offers the worker's newest scans.
    pub scans: Option<SharedScan>,
    /// Where accepted prompts are kept.
    pub prompts: Option<Arc<Mutex<crate::agents::prompts::Prompts>>>,
}

/// Who restarts an agent, and what for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartBy {
    /// The owner or an agent; with `force` mid-turn or with a question open.
    Owner { force: bool },
    /// The worker, onto what the harness loads now.
    Worker,
    /// The worker, to repair one it launched: one started by hand is refused
    /// with [`BY_HAND`]. `failed_since`: its last turn ended on a refused
    /// login, and the newest prompt it read since then is sent again.
    Repair { failed_since: Option<i64> },
}

/// How the refusal to repair an agent someone started by hand starts.
pub const BY_HAND: &str = "by_hand:";
/// How the refusal to repair one whose launch can't be repeated starts.
pub const NO_LAUNCH: &str = "launch:";

/// What agents call on a control handle.
pub trait Handle {
    fn call(&mut self, name: &str, arguments: Value) -> Result<Value>;
    /// Runs `read` on a scan younger than a read's limit.
    fn read(&mut self, read: &mut dyn FnMut(&mut dyn Handle));
    fn terminals(&self) -> &Terminals;
    fn auto_delete_view(
        &mut self,
    ) -> Result<(
        Vec<crate::agents::history::Entry>,
        Option<&'static str>,
        String,
    )>;
    fn integration_replaced(&mut self, id: &str) -> bool;
    fn restart(&mut self, id: &str, by: RestartBy) -> Result<Restarted>;
    fn send_as(
        &mut self,
        id: &str,
        text: &str,
        origin: crate::agents::prompts::Origin,
    ) -> Result<Value>;
    fn send_as_worker(&mut self, id: &str, text: &str, own: Own) -> Result<Value>;
    fn stop_and_delete(
        &mut self,
        conversation: &str,
        running: &[Value],
        settled: bool,
    ) -> Result<std::result::Result<usize, &'static str>>;
    fn tell_master(&mut self, text: &str, own: Own) -> Option<String>;
    /// `about` says what the parts of `text` are about, for one that waits.
    fn tell_team_update(
        &mut self,
        manager: &str,
        text: &str,
        about: &[super::relay::About],
    ) -> Option<String>;
    /// Asks another worker once to tell its `manager` a team update, under the
    /// request ID `id`: asked again under it, that worker tells it no second time.
    fn tell_elsewhere(&mut self, manager: &str, text: &str, id: &str)
    -> crate::agents::relay::Told;
}

/// [`Handle::read`] with an answer.
pub fn read<T>(control: &mut (impl Handle + ?Sized), read: impl FnOnce(&mut dyn Handle) -> T) -> T {
    let mut read = Some(read);
    let mut answer = None;
    control.read(&mut |control| answer = read.take().map(|read| read(control)));
    answer.expect("a read runs once")
}

/// Calls a typed method ([`vendetta_protocol::rpc`]) as [`Handle::call`] does.
pub fn request<R: vendetta_protocol::rpc::Request>(
    control: &mut (impl Handle + ?Sized),
    request: &R,
) -> Result<R::Reply> {
    let reply = control.call(R::METHOD, request.params()?)?;
    Ok(serde_json::from_value(reply)?)
}

type Opener = Box<dyn Fn(Arc<Terminals>, Open) -> Box<dyn Handle> + Send + Sync>;

static OPENER: OnceLock<Opener> = OnceLock::new();

/// How handles open: the control registers it before any area opens one. A
/// second registration panics.
pub fn install(opener: Opener) {
    assert!(
        OPENER.set(opener).is_ok(),
        "agents's control handles are installed once"
    );
}

/// A new control handle on `terminals`.
pub fn open(terminals: Arc<Terminals>, open: Open) -> Box<dyn Handle> {
    opener()(terminals, open)
}

fn opener() -> &'static Opener {
    OPENER
        .get()
        .expect("control handles are installed at startup")
}
