# Kitty HUD

Rules for `plugins/hud-kitty`.

## Files

- `plugins/hud-kitty`: the `vendetta-hud-kitty` plugin: panel rows, running-first recency, Kitty panel lifecycle and geometry over the focused Hyprland window, which terminals it holds and whether a chooser shows there from the worker's `window_viewports` (rechecked on `choosers`), the `view` renderer, and `toggle.rs`, its `start`, `stop`, and `toggle` commands and the `hud-kitty:` actions that run them.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- The optional Kitty HUD is a non-focusable Kitty layer panel inside the active local
  terminal's top-right corner on Hyprland. Never change tmux status options, pane
  layout, or zoom. Hide on other apps, undersized terminals, and while the full
  chooser is visible on that client. Inactive chooser tabs and other clients must
  not hide the panel. Ignore stale chooser records after crashes. Ask the worker
  what a window shows; never ask tmux or read the chooser's records. Running agents sort
  first, then recency. Control only the owned panel through its private socket and
  close it on shutdown. Test desktop panels without changing the user's focus.
  Inherit Kitty's configured font and size unless overridden in `[plugins.hud-kitty]`. Keep
  the panel's own tab bar hidden and its remote-control socket private.
  Keep status colors in the owned panel; do not inherit the launcher's `NO_COLOR`.
  Panel relaunches must survive replacing the installed binary while the HUD
  worker is running; launch its retained executable through the worker's proc link.
  Resolve stale Hyprland instance/display variables on startup and pass the live
  connection to HUD subprocesses. Preserve shell/tmux environments; do not guess
  between multiple desktops without a matching signature or display.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

Kitty HUD changes also run `python3 tests/tmux_hud_kitty.py`.
