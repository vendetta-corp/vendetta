//! What the `tools` and `library` plugins are made of: the skills and MCP
//! servers given to each target (`share`, the `tools` plugin), the library
//! they are kept in and the MCP gateway each target reaches the servers
//! through (`library`, `gateway`: the `library` plugin), and their config
//! (`settings`). Their sockets are `vendetta-socket-proxy`'s.
pub mod gateway;
pub mod library;
pub mod settings;
pub mod share;

pub use vendetta_socket_proxy::listen;

/// A product timer, shortened for a test's own plugin and bridges by
/// `VENDETTA_TEST_<NAME>_MS`, which only tests set; `real` otherwise.
pub fn timer(name: &str, real: std::time::Duration) -> std::time::Duration {
    std::env::var(format!("VENDETTA_TEST_{name}_MS"))
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(real, std::time::Duration::from_millis)
}
