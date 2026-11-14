//! Presentation code shared by the chooser and the HUD and tab plugins:
//! glyphs and colors, agent ranking, chooser visibility records, and the
//! per-server runtime files they share.

pub mod cards;
pub mod desktop;
pub mod hyprland;
pub mod icons;
pub mod plugin;
pub mod preview;
pub use muxscope_protocol::process;
pub mod rank;
pub mod runtime;
pub mod safe_file;
pub mod tasks;
pub mod team;
pub mod visibility;
