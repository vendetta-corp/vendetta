//! Presentation code the worker, the chooser, and the plugins share, none of
//! it tied to a terminal library: glyphs and colours, agent ranking, team
//! tags, chooser visibility records, the per-server runtime files, and the
//! plugin feed.

pub mod cards;
pub mod desktop;
pub mod hyprland;
pub mod icons;
pub mod plugin;
pub use muxscope_protocol::process;
pub mod rank;
pub mod runtime;
pub mod safe_file;
pub mod tasks;
pub mod team;
pub mod visibility;
