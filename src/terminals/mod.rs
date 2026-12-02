//! The worker's side of terminals and keys (crates/terminal/AGENTS.md): the terminals the core
//! launches into, a pane's screen, the desktop, and global shortcuts.

pub(crate) mod desktop;
pub(crate) mod screen;
pub(crate) mod shortcut;
pub(crate) mod terminal;
