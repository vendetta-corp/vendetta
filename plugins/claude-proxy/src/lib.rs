//! What the Claude proxy's binary is made of: the HTTP relay to the API
//! (`forward`), the admin's Claude login (`token`), and their skills and MCP
//! servers (`share`). The git proxy and its sockets are `muxscope-git-proxy`'s.
pub mod forward;
pub mod share;
pub mod token;

pub use muxscope_git_proxy::{git, listen};
