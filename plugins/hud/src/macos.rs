//! The HUD on macOS.
use crate::config;
use anyhow::{Result, bail};

pub fn serve(_loaded: config::Loaded) -> Result<()> {
    bail!("The macOS HUD is not part of this build yet")
}
