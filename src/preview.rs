//! The preview's capture of a pane; the emulator is `muxscope_ui_common::preview`.

pub(crate) use muxscope_ui_common::preview::*;

/// A pane's screen, captured for the preview.
pub(crate) fn capture(
    hosts: &crate::tui_host::Hosts,
    location: &crate::tui_host::TerminalRef,
) -> anyhow::Result<Preview> {
    let screen = hosts.screen_at(location)?;
    Ok(Preview::new(
        &screen.text,
        screen.width,
        screen.height,
        screen.cursor_x,
        screen.cursor_y,
        screen.cursor_visible,
    ))
}
