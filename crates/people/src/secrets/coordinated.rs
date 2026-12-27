//! The coordinator's `local://` for the owner at a joined worker: that worker
//! runs no `local-secrets`, so the owner's `secret save --vault MCP` goes over
//! the link to the coordinator's. An agent is never sent.

use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;
use vendetta_protocol::secrets::{Actor, ErrorCode, STATUS, service_for};
use vendetta_secrets::{Asker, coded};

use super::providers::unclear;

pub(super) const SCHEME: &str = "local";
pub(super) const PLUGIN: &str = "local-secrets";

/// Whether `local://` is the coordinator's for this worker: it is linked and
/// runs no `local-secrets` of its own (one that is starting or restarting
/// keeps its owner's `local://` here).
pub(super) fn forwarded() -> bool {
    vendetta_base::link::linked()
        && !vendetta_plugins::is_enabled(PLUGIN)
        && !vendetta_plugins::services::declares(&service_for(SCHEME), STATUS)
}

/// Whether `asker` is the owner: anyone else sees the coordinator's `local://`
/// as holding nothing, and saves nowhere in it.
pub(super) fn owner(asker: &Asker) -> bool {
    asker.context.actor == Some(Actor::Owner)
}

/// `method` of the coordinator's `local-secrets`, for the owner alone.
pub(super) fn call<A: Serialize, R: DeserializeOwned>(
    method: &str,
    args: &A,
    asker: &Asker,
) -> Result<R> {
    if !owner(asker) {
        return Err(coded(
            ErrorCode::Unavailable,
            "the coordinator's local:// is the owner's, not an agent's",
        ));
    }
    // Headroom over the coordinator's own 20 s wait for its `local-secrets`.
    let args = json!({"method": method, "args": serde_json::to_value(args)?});
    let unreached = |error: anyhow::Error| coded(ErrorCode::Unavailable, &format!("{error:#}"));
    let mut lease = vendetta_base::link::link()
        .context("The coordinator is not linked")
        .and_then(|link| link.lease())
        .map_err(unreached)?;
    let answer = lease
        .call(
            "coordinator_local_secret",
            args,
            std::time::Duration::from_secs(35),
        )
        .map_err(|error| failure(method, &format!("{error:#}")))?;
    serde_json::from_value(answer).map_err(|_| {
        coded(
            ErrorCode::Failed,
            &format!(
                "the coordinator answered {method} wrongly{}",
                unclear(method)
            ),
        )
    })
}

/// A call the coordinator was sent and did not serve: its own code and words stay, else
/// the link failed.
fn failure(method: &str, text: &str) -> anyhow::Error {
    match ErrorCode::of(text) {
        Some(_) => anyhow::anyhow!(text.to_owned()),
        // Refused before its `local-secrets` was asked.
        None if text.starts_with(vendetta_protocol::rpc::hosts::PROVISIONED_HOST) => {
            coded(ErrorCode::Unavailable, text)
        }
        None => coded(
            ErrorCode::Unavailable,
            &format!("{text}{}", unclear(method)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::secrets::{SAVE, SEARCH};

    #[test]
    fn a_save_the_coordinator_did_not_answer_may_have_saved() {
        let lost = "Timed out waiting for the coordinator";
        let said = failure(SAVE, lost).to_string();
        assert!(
            said.starts_with(&format!("secrets_unavailable: {lost}; it may have saved")),
            "{said}"
        );
        for (method, text) in [
            (SEARCH, lost),
            (SAVE, "secrets_exists: the vault holds that title already"),
            (SAVE, "provisioned_host: worker w saves no secrets here"),
        ] {
            let said = failure(method, text).to_string();
            assert!(!said.contains("may have saved"), "{said}");
        }
    }
}
