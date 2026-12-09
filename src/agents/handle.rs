//! What agents call on the worker's control handle (`control::methods::Control`,
//! docs/dev/agents.md), which registers how one opens ([`install`]).

use crate::terminals::terminal::Terminals;
use anyhow::Result;
use serde_json::Value;
use std::{
    any::Any,
    sync::{Arc, Mutex, OnceLock},
};
use vendetta_protocol::rpc::agents::Restarted;

/// A listing as the control server publishes it: its agents.
pub(crate) type Listing = Arc<Vec<Value>>;

/// The newest scan any of one worker's connections took, which the control
/// keeps; areas only hand it on to the handles they open.
#[derive(Clone, Default)]
pub(crate) struct SharedScan(pub(crate) Arc<Mutex<Option<Arc<dyn Any + Send + Sync>>>>);

/// How a handle opens: on which terminals, and which of the control's
/// limits it keeps.
#[derive(Default)]
pub(crate) struct Open {
    /// To the host's own agents only.
    pub(crate) local_only: bool,
    /// Never to a peer's.
    pub(crate) without_peers: bool,
    /// Listings leave out this host's own agents, conversations, and panes.
    pub(crate) sandboxes_only: bool,
    /// The manager relay: its prompts leave a quiet turn quiet.
    pub(crate) for_relay: bool,
    /// Who the owner is, when not the caller's own.
    pub(crate) owner: Option<crate::agents::owner::Owner>,
    /// Takes and offers the worker's newest scans.
    pub(crate) scans: Option<SharedScan>,
    /// Where accepted prompts are kept.
    pub(crate) prompts: Option<Arc<Mutex<crate::agents::prompts::Prompts>>>,
}

/// What agents call on a control handle.
pub(crate) trait Handle {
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
    fn restart(&mut self, id: &str, force: bool, failed_since: Option<i64>) -> Result<Restarted>;
    fn send_as(
        &mut self,
        id: &str,
        text: &str,
        origin: crate::agents::prompts::Origin,
    ) -> Result<Value>;
    fn send_as_worker(&mut self, id: &str, text: &str, name: &str) -> Result<Value>;
    fn stop_and_delete(
        &mut self,
        conversation: &str,
        running: &[Value],
        settled: bool,
    ) -> Result<std::result::Result<usize, &'static str>>;
    fn tell_master(&mut self, text: &str, name: &str) -> Option<String>;
    fn tell_team_update(&mut self, manager: &str, text: &str) -> Option<String>;
}

/// [`Handle::read`] with an answer.
pub(crate) fn read<T>(
    control: &mut (impl Handle + ?Sized),
    read: impl FnOnce(&mut dyn Handle) -> T,
) -> T {
    let mut read = Some(read);
    let mut answer = None;
    control.read(&mut |control| answer = read.take().map(|read| read(control)));
    answer.expect("a read runs once")
}

/// Calls a typed method ([`vendetta_protocol::rpc`]) as [`Handle::call`] does.
pub(crate) fn request<R: vendetta_protocol::rpc::Request>(
    control: &mut (impl Handle + ?Sized),
    request: &R,
) -> Result<R::Reply> {
    let reply = control.call(R::METHOD, request.params()?)?;
    Ok(serde_json::from_value(reply)?)
}

type Opener = Box<dyn Fn(Arc<Terminals>, Open) -> Box<dyn Handle> + Send + Sync>;

static OPENER: OnceLock<Opener> = OnceLock::new();

/// How handles open: the control registers it before any area opens one.
pub(crate) fn install(opener: Opener) {
    let _ = OPENER.set(opener);
}

/// A new control handle on `terminals`.
pub(crate) fn open(terminals: Arc<Terminals>, open: Open) -> Box<dyn Handle> {
    opener()(terminals, open)
}

fn opener() -> &'static Opener {
    OPENER
        .get()
        .expect("control handles are installed at startup")
}

/// The Master's name wherever Vendetta shows it, whatever its conversation's.
pub(crate) const MASTER: &str = "Master";

/// A handle's agent is gone, or its pid runs another program now (a wrapper
/// that exec'd its provider): nothing reached it, and a new listing names it
/// again if it still runs.
#[derive(Debug)]
pub(crate) struct Stale;

impl std::fmt::Display for Stale {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Agent closed or restarted; refresh list_agents")
    }
}

impl std::error::Error for Stale {}

/// Whether a prompt would end its agent's session, which only its owner may.
pub(crate) fn quits(text: &str) -> bool {
    quit_command(text)
}

/// A harness command that ends the session: `/exit` and `/quit`, as the
/// harnesses name them, and their short forms.
fn quit_command(text: &str) -> bool {
    let command = text.split_whitespace().next().unwrap_or_default();
    matches!(
        command.to_ascii_lowercase().as_str(),
        "/exit" | "/quit" | "/q" | "/bye"
    )
}

/// `idle_state` as a listing shows it, before the worker reads the Mod's
/// records: idle or waiting with no question, or unknown because its Mod
/// stopped reporting, which `idle_agent_status` judges by the state it last
/// knew.
pub(crate) fn listed_quiet(agent: &Value) -> bool {
    agent["question_pending"] != true
        && match agent["state"].as_str() {
            Some("idle" | "input") => true,
            Some("unknown") => agent["bridge_stale_ms"].is_i64(),
            _ => false,
        }
}

/// A stale Mod's last known state stops an agent only once it has been
/// stale longer than the idle timeout; any other agent passes.
pub(crate) fn stale_long_enough(agent: &Value, timeout_ms: i64, now_ms: i64) -> bool {
    agent["state"] != "unknown"
        || agent["bridge_stale_ms"]
            .as_i64()
            .is_some_and(|at| now_ms.saturating_sub(at) >= timeout_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quit_commands_are_recognized_and_nothing_else() {
        for text in ["/exit", " /quit ", "/Q", "/exit now"] {
            assert!(quits(text), "{text}");
        }
        for text in ["exit", "/exits", "please /exit", "/compact"] {
            assert!(!quits(text), "{text}");
        }
    }

    #[test]
    fn a_listed_agent_is_quiet_idle_or_with_its_mod_stale_and_stops_once_stale_long_enough() {
        let agent = |state: &str, stale: Option<i64>, question: bool| {
            let mut agent = json!({"state": state, "question_pending": question});
            if let Some(at) = stale {
                agent["bridge_stale_ms"] = json!(at);
            }
            agent
        };
        assert!(listed_quiet(&agent("idle", None, false)));
        assert!(listed_quiet(&agent("input", None, false)));
        assert!(!listed_quiet(&agent("idle", None, true)));
        assert!(!listed_quiet(&agent("running", None, false)));
        // Unknown alone is never quiet; with its Mod stale it is, for the worker to judge.
        assert!(!listed_quiet(&agent("unknown", None, false)));
        assert!(listed_quiet(&agent("unknown", Some(1_000), false)));
        assert!(!listed_quiet(&agent("unknown", Some(1_000), true)));
        // Stale for less than the timeout, it waits; any other state passes.
        assert!(!stale_long_enough(
            &agent("unknown", Some(1_000), false),
            10_000,
            5_000
        ));
        assert!(stale_long_enough(
            &agent("unknown", Some(1_000), false),
            10_000,
            11_000
        ));
        assert!(stale_long_enough(&agent("idle", None, false), 10_000, 0));
    }
}
