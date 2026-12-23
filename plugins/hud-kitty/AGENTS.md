# Kitty HUD

Rules for `plugins/hud-kitty`.

## Behavior to preserve

The owner's rules: change them only when asked; add new ones here.

- A non-focusable Kitty layer panel in the active local terminal's top-right corner on
  Hyprland. Never change tmux status options, pane layout, or zoom.
- Hide on other apps, undersized terminals, and while the full chooser shows on that client;
  inactive chooser tabs and other clients never hide it. Ask the worker what a window shows
  (`window_viewports`); never ask tmux or read the chooser's records.
- Running agents first, then recency.
- Control only the owned panel through its private socket; close it on shutdown. Keep its
  tab bar hidden and remote-control socket private.
- Inherit Kitty's font and size unless `[plugins.hud-kitty]` overrides them. Keep status
  colors; do not inherit the launcher's `NO_COLOR`.
- Relaunches must survive replacing the installed binary while the HUD runs: launch its
  retained executable through the worker's proc link.
- Resolve stale Hyprland instance and display variables at startup and pass the live
  connection to subprocesses. Keep shell and tmux environments; never guess between desktops
  without a matching signature or display.
- Test without changing the owner's focus.
