//! Which harnesses start an agent on this computer's host now: what Auto picks a
//! computer by, told the coordinator, and checked again by the one picked.

use vendetta_agents::agents::{harness_plugins, harnesses};
use vendetta_base::harnesses as registry;
use vendetta_people::claude_proxy;
use vendetta_protocol::LoginProvider;
use vendetta_protocol::rpc::{
    coordinator::HarnessHere,
    launch::LoginPick,
    projects::{HOST, refusals},
    ui::LoginSource,
};

/// Why no agent of `provider` starts here on `login`, or on its default, with a
/// refusal's code: its program is missing, a placement rule denies it, or it is
/// signed out, as far as that is known.
pub fn refused(provider: &str, login: Option<LoginPick>) -> Option<String> {
    let unavailable = |why: String| Some(format!("{}: {why}", refusals::HARNESS_NOT_READY));
    if let Some(program) = harnesses::unfound(provider) {
        return unavailable(harnesses::lacks(provider, &program));
    }
    let taken = match crate::rules::resolve(HOST, provider, login) {
        Ok(taken) => taken,
        Err(error) => return Some(format!("{error:#}")),
    };
    match taken.pick() {
        Some(pick) if pick.source == LoginSource::Coordinator => {
            // Unknown is no refusal: the launch finds out.
            if claude_proxy::coordinator_has(pick.provider) != Some(false) {
                return None;
            }
            unavailable(format!(
                "the coordinator has no {} login",
                pick.provider.label()
            ))
        }
        _ if harnesses::signed_in(provider, &taken.logins) == Some(false) => {
            unavailable(format!("{provider} is signed out"))
        }
        _ => None,
    }
}

/// Every harness agents start on here; none while their plugins still start.
pub fn harnesses() -> Option<Vec<HarnessHere>> {
    if harness_plugins::undeclared() {
        return None;
    }
    let launchable = registry::launchable().map(|harness| harness.plugin.id().to_owned());
    Some(
        launchable
            .map(|harness| HarnessHere {
                refused: refused(&harness, None).map(|refused| {
                    // Its reader names the computer beside it, not the code.
                    let why = refused.split_once(": ").map(|(_, why)| why.to_owned());
                    why.unwrap_or(refused)
                }),
                harness,
            })
            .collect(),
    )
}

/// What the coordinator says of its logins now: another answer may be another
/// verdict of [`harnesses`].
pub fn coordinators() -> [Option<bool>; 3] {
    [
        LoginProvider::Claude,
        LoginProvider::Codex,
        LoginProvider::Google,
    ]
    .map(claude_proxy::coordinator_has)
}
