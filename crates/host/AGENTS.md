# Terminal hosts and keys

Rules for hosts (`crates/host`, `src/hosts/host.rs`, `crates/tmux`, `plugins/host-tmux`, `plugins/host-kitty`), global keys (`plugins/shortcuts`, `src/hosts/shortcut.rs`), and tmux tab labels.

## Files

- `crates/host`: `vendetta-host`, what a terminal or multiplexer provides, in neutral terms: the pane model, `Backend`, viewports, a host's `keys` table and `Applied`, which keeps a host's bindings file in step with the config (`keys.rs`), and the socket protocol a host serves (`rpc.rs`).
- `crates/host/src/client.rs`: `Hosts`, every host of this user behind `Backend`, found over their sockets, routing by the kind in a server identity and showing a pane through whichever viewport can. The worker and the chooser each build one with their own `Settings`: the default host kind, how to raise a desktop window, and, in unit tests, no discovery and an in-process tmux.
- `src/hosts/host.rs`: the worker's `Hosts`, the client with `[launch] host` and the `Host` trait the core's launch rules run on. `Control` and schedule dispatch use only this. A launch with no place to follow goes to `[launch] host`.
- `plugins/host-tmux`: the `vendetta-host-tmux` plugin, tmux as a host for the worker's tmux server (`[plugins.host-tmux] socket`): it binds `[plugins.host-tmux.keys]` in that server, `labels.rs` is its optional tab labels, and `programs.rs` reads OSC 7501 from each pane's output (`program_status`).
- `crates/host/src/program.rs`: OSC 7501, the Program Status Protocol: parsing, a terminal's records, and the record a pane carries (`Pane.program`) with the process that reported it. `src/agents/programs.rs` lists such programs as agents of the built-in `program` harness.
- `plugins/host-kitty`: the `vendetta-host-kitty` plugin, Kitty as a host over its remote control: `tree.rs` maps Kitty windows to panes, `discover.rs` finds running Kitties, `labels.rs` titles tabs, `shortcuts.rs` keeps `[plugins.host-kitty.keys]` included from kitty.conf and reloaded, and `kitten.py` runs inside Kitty to route the global keys, open the chooser's panel, and type guarded input.
- `docs/terminals.md`: the tmux, Kitty, and combined setups. `docs/hosts.md`: the host wire protocol, which changes with `rpc.rs`.
- `crates/tmux`: the `vendetta-tmux` crate, the tmux host: the pane tree and server identity, navigation, capture, popups, input pinned to a pane's exact process (`input.rs`), and native agent panes in each project's Agents window (`managed.rs`). It knows nothing about agents.
- `plugins/shortcuts`: the `vendetta-shortcuts` plugin: desktop-wide keys on Hyprland. The worker and plugins offer actions by name (`set_actions`; the worker's own `vendetta:` actions come from `src/hosts/shortcut.rs`), and `[plugins.shortcuts.keys]` gives them keys, bound in Hyprland's Lua with a keepalive (`hyprland.rs`), or served on macOS to the Vendetta app (`macos.rs`; the app's `Shortcuts.swift`, protocol in its Core's `ShortcutsProtocol.swift`), which holds them as global hotkeys and says which was pressed and the app in front. It also serves the `desktop` service, `focus_window` and `focused_window`, which the core's `src/hosts/desktop.rs` calls and `src/control/methods/desktop.rs` (`focus_agent`, `focus_window`, `window_viewports`) builds on, so no other process moves desktop focus. `src/hosts/shortcut.rs` is also `vendetta shortcut`, what a pressed key does where the owner is, or in one host with `--host`.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Three setups stay equal for every host: a multiplexer alone, a terminal alone, and a
  terminal with a multiplexer inside. No host names another: the core works out how
  viewports nest from process ancestry, never from environment variables, which panes
  inherit stale. The outermost local terminal with a plugin handles a global key,
  forwarding only to a connection to another machine or an open chooser; a popup never
  switches tabs to open. On Hyprland the shortcuts plugin binds the keys its config gives
  actions the worker and plugins offer by name, never a key an action's owner names,
  across the desktop, while the action is offered, held by a keepalive, so Hyprland drops them
  if it dies, and bound again when Hyprland reloads. On macOS the Vendetta app holds them
  while connected and never runs an action itself; it tells the plugin the key and the app
  in front. A desktop key acts as the focused window would: a host's own key in its
  window, a multiplexer's binding in a terminal running it, else the chooser floating
  over the window. Tests give the shortcuts plugin a stand-in Hyprland
  (`tests/stand_in_hyprland.py`) or a stand-in Mac app, never the owner's desktop.
  Each host binds Vendetta's keys from its own `keys` table and
  binds them again when the table changes, with no restart: its file lives in the state
  directory, tmux's sourced into its server (again after the server restarts), Kitty's
  included from kitty.conf and reloaded by each running Kitty. A table that does not
  parse leaves the keys as they were. Tests that run the Kitty host isolate
  `XDG_CONFIG_HOME`, so kitty.conf is theirs. Kitty encodes Alt+Shift+letter as CSI u even
  for a program that never asked; forward it as ESC and the capital. Kitty's `foreground_processes` is empty for a tmux client (its
  parser splits on the space in `tmux: client`), so its kitten reads the foreground
  group itself. A host restarting must not read as agents moving or ending.
- OSC 7501 under tmux: tmux drops it, so `programs.rs` pipes each pane with no pipe
  (`pipe-pane -O -o`) to `vendetta-host-tmux tap`, which hands the pipe's descriptor
  to the plugin and exits: one process reads every pane. Never replace or close a pipe
  the owner set: the plugin lists its pipes in `$STATE/tmux/program-pipes.json`
  (never a pane option: setting one redraws every client), closes them as it ends,
  and replaces a pipe an earlier host left, which tmux keeps until the pane next writes. Never answer the `OSC 7501 ; ?`
  probe through pane input. A program is listed only while the process that reported
  runs and is no shell, and never where a harness's agent is.
- tmux tab labels are opt-in through `[plugins.host-tmux] tab_labels`, independent
  of the HUD or desktop. Publish only the owned per-window `@vendetta-tab-label`; preserve names,
  automatic renaming, layouts, bindings, and theme formats. Clear labels when
  agents exit or monitoring stops. Dedupe linked panes; show multiple agents in
  pane order. Keep title text literal and set Vendetta's text foreground explicitly
  after colored icons; preserve the theme's active/inactive backgrounds. tmux's
  default foreground can be a tab-number or separator color. Use the existing
  monitor, titles, and per-glyph font fallbacks.

## Validation

Host changes also run `python3 tests/no_tmux.py`, a worker on a machine with no tmux,
whose folder for its socket has never existed.

Desktop shortcut changes also run `python3 tests/shortcuts.py`, which checks the plugin
binds the keys of offered actions on a stand-in Hyprland, again after a change or a
reload, and removes them as it ends, then serves them to a stand-in Mac app whose press
runs the action.
Shortcut changes also run `python3 tests/tmux_keys.py`, which checks the tmux host binds
its keys table on an owned server, again after the table changes or the server restarts.
Host, viewport, global key, or chooser changes also run `python3 tests/kitty_host.py`,
which runs Kitty alone and with tmux on an owned `--start-as=hidden` Kitty, with no window
and no focus change. It needs a Wayland or X11 display, not a lit monitor.

Keyboard protocol or terminal setup changes also run `python3 tests/kitty_input.py
--to unix:/path/to/kitty.sock`, adding `--socket` for the live tmux server. This
uses Kitty's configured mappings and key encoder in an owned background tab,
including Num Lock/Caps Lock arrows and Alt+Shift+S. Give it an owned hidden Kitty
loading only `integrations/kitty.conf`, launched with `TMUX` and `KITTY_*` unset: with
the Kitty host's file loaded, Kitty takes those keys itself and opens panels. Injecting encoded bytes alone does not verify the
terminal's key handling.

Program status changes also run `python3 tests/program_status.py`, a program reporting
OSC 7501 in an owned tmux server's pane, listed through an owned worker.

Tab label changes also run `python3 tests/tmux_tabs.py`, which checks the rendered
status bar on isolated servers without requiring a desktop.
