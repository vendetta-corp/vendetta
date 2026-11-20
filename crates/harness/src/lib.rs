//! The contract between Vendetta's worker and each harness, the agent
//! program it observes and launches: the calls the worker makes
//! ([`Harness`]), their data ([`wire`]), and the private socket a harness
//! plugin serves them on ([`rpc`]).

mod declaration;
pub mod detect;
mod harness;
pub mod rpc;
pub mod status;
pub mod wire;

pub use declaration::{check, valid_model};
pub use harness::{CONTRACT, Harness};
