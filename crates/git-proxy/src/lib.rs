//! A git login served to others' git: the git proxy over a SOCKS socket
//! (`git`), the sockets it is served on, one per target (`listen`), and the
//! HTTP/1.1 relay under it (`http`). The git proxy plugin serves the admin's
//! git login with it, the GitHub plugin each person's own, and the Claude
//! proxy its sockets and relay.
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

/// This program's name, which its log lines start with.
pub fn program() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        std::env::args_os()
            .next()
            .and_then(|path| {
                std::path::Path::new(&path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "vendetta".into())
    })
}
