//! The HUD on macOS: the Muxscope app draws the cards this process serves.
use crate::{config, open, renderer};
use anyhow::Result;

pub fn serve(loaded: config::Loaded) -> Result<()> {
    let socket = loaded.socket.clone();
    renderer::serve(loaded, move |pane| {
        open::agent_in_latest_client(&socket, pane)
    })
}
