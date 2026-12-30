# HUD

Also `crates/hyprland-ui`. Command sections' format:
`docs/hud-sections.md`. On macOS the app draws the cards
(`plugins/dictation-macos/Sources/VendettaDictation/HUD.swift`, protocol `HUDProtocol.swift`)
from `renderer.rs`'s private socket and sends back clicks, minimizing, and place; it never
runs a click itself.

## Behavior to preserve

- The HUD never takes the keyboard and takes the pointer only over its cards.
- One `[plugins.hud]` serves every desktop with the same settings and meaning; `platform` is
  an override, never required.
- On Hyprland without a live Wayland display (a worker started before the desktop) it connects
  to the live Hyprland desktop's.
- It is a view: an agent click opens it through the worker's `focus_agent` and never sends
  input; it asks no terminal or desktop itself. The to-do section never edits tasks and shows
  nothing from an incomplete hub snapshot.
- Command sections are literal text, never markup; a click runs its argv without a shell;
  section programs end with the HUD.
- Cards are one column in the configured order, the dictation's slot among them. Each card's
  minimized state is a file under the runtime directory, so a key can flip it; with
  `collapse = "hover"` it opens while hovered. The column's dragged place is kept on screen in
  a file under the state directory.
- Test without changing the owner's focus or moving the pointer.

## Validation

`python3 tests/hyprland_panels.py` needs a
Hyprland session and the `vendetta-hud` build (`-p vendetta-hud`); `--snapshots DIR` keeps a
picture of each card. It skips while every monitor sleeps, or while a window is fullscreen on
the focused one, where the HUD goes.
