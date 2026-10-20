//! Shared vocabulary between the Muxscope core and its plugins.

mod client;
mod provider;
mod wire;

pub use client::{Client, Uncertain, uncertain};
pub use provider::Provider;
pub use wire::{
    Event, Frame, Hello, MAX_FRAME, PROTOCOL, SOCKET_ENV, Subscribe, Topic, Welcome, read_frame,
    socket_path, write_frame,
};
