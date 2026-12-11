//! What placement rules deny a harness on a place, from `agents options`'
//! `placement` (docs/app-protocol.md, "Options"), as every app grays it.

use serde::Serialize;
use vendetta_app_wire::LaunchOptions;

use crate::logins::KitLoginEntry;

/// What placement rules say of a harness on a place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitPlacementVerdict {
    /// The harness may not start there: show it grayed with `reason`.
    pub denied: bool,
    pub reason: Option<String>,
    /// Its Login row there.
    pub logins: Vec<KitLoginEntry>,
}

/// What placement rules say of `provider` on `place` (empty: the host).
pub fn verdict(options: &LaunchOptions, place: &str, provider: &str) -> KitPlacementVerdict {
    let reason = crate::logins::verdict_of(options, place, provider)
        .and_then(|verdict| verdict.reason.clone());
    KitPlacementVerdict {
        denied: reason.is_some(),
        reason,
        logins: crate::logins::row(options, place, provider),
    }
}
