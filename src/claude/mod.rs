//! The Claude Mod's worker side (integrations/claude/AGENTS.md): its private
//! transport (`bridge`), installation (`install`), and its composer as the
//! terminal shows it (`composer`).

pub(crate) mod bridge;
pub(crate) mod composer;
pub(crate) mod install;
