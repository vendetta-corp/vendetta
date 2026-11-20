//! The contract between Vendetta's worker and each harness, the agent
//! program it observes and launches: the calls the worker makes
//! ([`Harness`]), their data ([`wire`]), and the private socket a harness
//! plugin serves them on ([`rpc`]).

mod harness;
pub mod rpc;
pub mod wire;

pub use harness::{CONTRACT, Harness};
