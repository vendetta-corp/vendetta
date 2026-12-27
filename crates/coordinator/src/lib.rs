//! The coordinator layer of the `vendetta` binary: the coordinator that links
//! an owner's workers, and updates. It builds on `vendetta-projects`.

#![warn(unreachable_pub)]

pub mod app_devices;
pub mod coordinator;
pub mod service;
pub mod update;
