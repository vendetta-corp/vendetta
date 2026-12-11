//! What the tools plugin's binary is made of: the admin's skills and MCP
//! servers (`share`), the MCP gateway each target reaches them through
//! (`gateway`), the bridge a target's Claude starts for it (`mcp_bridge`,
//! run by `vendetta mcp-bridge`), and its config (`settings`). Its sockets
//! are `vendetta-git-proxy`'s.
pub mod gateway;
pub mod mcp_bridge;
pub mod settings;
pub mod share;

pub use vendetta_git_proxy::{listen, on_coordinator};

/// A product timer, shortened for a test's own plugin and bridges by
/// `VENDETTA_TEST_<NAME>_MS`, which only tests set; `real` otherwise.
pub fn timer(name: &str, real: std::time::Duration) -> std::time::Duration {
    std::env::var(format!("VENDETTA_TEST_{name}_MS"))
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(real, std::time::Duration::from_millis)
}
