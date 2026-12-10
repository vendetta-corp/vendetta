//! The people layer of the `vendetta` binary: people and sharing, sandboxes,
//! hosts, the Claude and git proxies, logins, and secrets. It builds on
//! `vendetta-agents`; what it asks of the areas above is `people::above`,
//! which the binary registers.

#![warn(unreachable_pub)]

pub mod claude_login;
pub mod claude_proxy;
pub mod credentials;
pub mod git_proxy;
pub mod hosts;
pub mod identity;
pub mod login_bridge;
pub mod people;
pub mod proxies;
pub mod secrets;
