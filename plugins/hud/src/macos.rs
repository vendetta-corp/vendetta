//! The HUD on macOS: the Muxscope app draws the cards this process serves.
use crate::{config, renderer};
use anyhow::Result;

pub fn serve(loaded: config::Loaded) -> Result<()> {
    renderer::serve(loaded)
}
