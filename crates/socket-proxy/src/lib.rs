//! Generic Unix socket listeners (`SO_PEERCRED`, per-target/person/total
//! connection limits) (`listen`), HTTP/1.1 relay (`http`), and proxy status
//! command helpers (`status`), shared by the proxy and gateway plugins.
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
    vendetta_protocol_rt::on_coordinator()
}
