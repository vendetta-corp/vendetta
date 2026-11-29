//! What the Claude proxy's binary is made of: the HTTP relay to the API
//! (`forward`), the admin's Claude login (`token`), and their skills and MCP
//! servers (`share`), and the bridge to a shared server a target's Claude
//! starts (`mcp_bridge`, run by `vendetta mcp-bridge`). Its sockets and HTTP relay are `vendetta-git-proxy`'s.
pub mod forward;
pub mod mcp_bridge;
pub mod share;
pub mod token;

pub use vendetta_git_proxy::{listen, on_coordinator};

/// A product timer, shortened for a test's own proxy and bridges by
/// `VENDETTA_TEST_<NAME>_MS`, which only tests set; `real` otherwise.
pub fn timer(name: &str, real: std::time::Duration) -> std::time::Duration {
    std::env::var(format!("VENDETTA_TEST_{name}_MS"))
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(real, std::time::Duration::from_millis)
}
