//! A git login served to others' git: the git proxy over a SOCKS socket
//! (`git`), the sockets it is served on, one per target (`listen`), and the
//! HTTP/1.1 relay under it (`http`). The Claude proxy serves the admin's git
//! login with it, and the GitHub plugin each person's own.
pub mod git;
pub mod http;
pub mod listen;

use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}
