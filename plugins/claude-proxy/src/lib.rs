//! What the Claude proxy's binary is made of: the HTTP relay to the API
//! (`forward`) and the admin's Claude login (`token`); beside it, Codex's
//! (`codex`) and Antigravity's (`agy`) logins, relayed by `login_proxy`. Its sockets and HTTP
//! relay are `vendetta-socket-proxy`'s; skills and MCP servers are the tools
//! plugin's.
pub mod agy;
pub mod codex;
pub mod forward;
pub mod limits;
pub mod login_proxy;
pub mod policy;
pub mod run;
mod status;
pub mod token;

pub use vendetta_socket_proxy::listen;

/// A product timer, shortened for a test's own proxy by
/// `VENDETTA_TEST_<NAME>_MS`, which only tests set; `real` otherwise.
pub fn timer(name: &str, real: std::time::Duration) -> std::time::Duration {
    std::env::var(format!("VENDETTA_TEST_{name}_MS"))
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(real, std::time::Duration::from_millis)
}
