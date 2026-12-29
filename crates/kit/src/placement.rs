//! What placement rules deny a harness on a place, from `agents options`'
//! `placement` (docs/app-protocol.md, "Options"), as every app grays it.

use vendetta_app_wire::LaunchOptions;

/// Why placement rules keep `provider` off `place`; none where it may start.
pub fn denied(options: &LaunchOptions, place: &str, provider: &str) -> Option<String> {
    crate::logins::verdict_of(options, place, provider)?
        .reason
        .clone()
}
