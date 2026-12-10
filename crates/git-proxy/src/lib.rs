//! A git login served to others' git: the git proxy over a SOCKS socket
//! (`git`), the sockets it is served on, one per target (`listen`), and the
//! HTTP/1.1 relay under it (`http`). The git proxy plugin serves the admin's
//! git login with it, the GitHub plugin each person's own, and the Claude
//! proxy its sockets and relay; both proxies' `status` command is `status`.
pub mod git;
pub mod http;
pub mod listen;
pub mod status;

pub use vendetta_protocol::now_ms;

/// This program's name, which its log lines start with.
pub fn program() -> &'static str {
    vendetta_instance::instance_local! {
        static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    }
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

/// Whether this proxy is a coordinator's, whose every target is a whole
/// worker: the coordinator starts its plugins with `VENDETTA_COORDINATOR_PLUGIN`.
pub fn on_coordinator() -> bool {
    vendetta_instance::var_os("VENDETTA_COORDINATOR_PLUGIN").is_some()
}
