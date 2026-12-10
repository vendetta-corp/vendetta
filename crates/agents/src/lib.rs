//! The agents layer of the `vendetta` binary: agents (discovery, status,
//! launch, the relay, history) and the terminals they are shown in. It
//! builds on `vendetta-base`; what it asks of the areas above is
//! `agents::above`, which the binary registers.

#![warn(unreachable_pub)]

pub mod agents;
pub mod terminals;
