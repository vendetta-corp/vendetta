//! What people call on the worker's control handle, beyond agents' own
//! ([`vendetta_agents::agents::handle`]).

use super::remote::PassedOn;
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
    /// Whether the owner calls; an error while a worker just started cannot tell.
    fn is_owner(&self) -> Result<bool>;
    fn require_owner(&self, name: &str) -> Result<()>;
    fn require_owner_or_worker(&self, name: &str) -> Result<()>;
    /// As `require_owner_or_worker`, and the schedule worker too.
    fn require_scheduler_or_owner(&self, name: &str) -> Result<()>;
    /// As `require_owner`, and over the coordinator's link only an owner's worker.
    fn require_linked_owner(&self, name: &str) -> Result<()>;
    fn server_key(&self) -> Result<String>;
    /// Takes `request_id` out of a retried method's `params`, `person`'s when
    /// one asks across a share: `Some` is the answer of the same command
    /// asked before, which runs nothing. Else it runs, and [`Self::end_asked`]
    /// takes its result.
    fn begin_asked(
        &mut self,
        person: Option<&str>,
        method: &str,
        params: &mut Value,
    ) -> Result<Option<Result<Value>>>;
    /// Records how the command [`Self::begin_asked`] let run ended: what to
    /// answer.
    fn end_asked(&mut self, result: Result<Value>) -> Result<Value>;
    /// Before `method`, if it is the command being asked, is passed on `to`
    /// another worker with `args`: gives `args` its request ID, so that
    /// worker runs it once however often it is asked.
    fn pass_on(&mut self, method: &str, to: PassedOn, args: &mut Value) -> Result<()>;
    /// Where the `method` being asked was passed on when first asked.
    fn passed_on(&self, method: &str) -> Option<PassedOn>;
    /// Where `person`'s `method` under request ID `id` was passed on, however
    /// it ended.
    fn went(&self, person: &str, method: &str, id: &str) -> Option<PassedOn>;
}

/// What a routed `read_agent_tool` asks before anything is forwarded: its
/// caller is the owner (`owner`, which refuses `owner_only`), and it names a
/// conversation, never a handle, which the owner's check would skip.
pub fn ask_tool(owner: impl FnOnce() -> Result<()>, name: &str, args: &Value) -> Result<()> {
    owner()?;
    anyhow::ensure!(
        args.get("id").is_none(),
        "invalid: {name} names a conversation, not a handle"
    );
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tool_call_is_the_owners_and_names_a_conversation_never_a_handle() {
        let refused = || -> Result<()> { anyhow::bail!("owner_only: read_agent_tool") };
        let named = json!({"conversation_key": "k", "key": "kaaaaaaaaaaaa"});
        let handle = json!({"id": "h1", "conversation_key": "k", "key": "kaaaaaaaaaaaa"});
        // Not the owner: refused first, with or without a handle.
        for args in [&named, &handle] {
            let error = ask_tool(refused, "read_agent_tool", args).unwrap_err();
            assert!(error.to_string().starts_with("owner_only:"), "{error}");
        }
        // The owner: a handle is refused, a conversation goes on.
        let error = ask_tool(|| Ok(()), "read_agent_tool", &handle).unwrap_err();
        assert!(error.to_string().starts_with("invalid:"), "{error}");
        ask_tool(|| Ok(()), "read_agent_tool", &named).unwrap();
    }
}
