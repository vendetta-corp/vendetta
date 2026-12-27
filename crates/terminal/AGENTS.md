# Terminals and keys

Rules for terminals (`crates/terminal`, `terminals::terminal`, `crates/tmux`,
`plugins/terminal-tmux`, `plugins/terminal-kitty`), global keys (`plugins/shortcuts`,
`src/chooser/shortcut.rs`), and tmux tab labels. Setups: `docs/terminals.md`; the wire
protocol, which changes with `rpc.rs`: `docs/terminal-protocol.md`.

## Where things live

- OSC 7501 (Program Status Protocol): `crates/terminal/src/program.rs`; tmux's reader is
  `plugins/terminal-tmux/src/programs.rs`; programs become agents in `agents::programs`.
- Kitty's in-terminal side (global keys, the chooser panel, guarded input):
  `plugins/terminal-kitty/kitten.py`.
- Desktop keys on macOS: the app's `Shortcuts.swift`, protocol `ShortcutsProtocol.swift`.
- `plugins/shortcuts` also serves the `desktop` service (`focus_window`, `focused_window`):
  no other process moves desktop focus.

## Behavior to preserve

The owner's rules: change them only when asked; add new ones here.

### Setups and keys

- Three setups stay equal for every terminal: a multiplexer alone, a terminal alone, and a
  terminal with a multiplexer inside. No terminal names another: viewport nesting comes from
  process ancestry, never environment variables (panes inherit them stale).
- The outermost local terminal with a plugin handles a global key, forwarding only to a
  connection to another host or an open chooser. A popup never switches tabs to open.
- A desktop key acts as the focused window would: a terminal's key in its window, a
  multiplexer's binding in a terminal running it, else the chooser floating over the window.
- Hyprland: the shortcuts plugin binds the keys its config gives offered actions, never a key
  an action's owner names, only while offered, held by a keepalive (Hyprland drops them if it
  dies), bound again on Hyprland reload. macOS: the app holds them while connected, never runs
  an action itself, and tells the plugin the key and the front app.
- Each terminal binds Vendetta's keys from its own `keys` table, again on change with no
  restart: tmux's file sourced into its server (again after it restarts), Kitty's included
  from kitty.conf and reloaded. A table that does not parse leaves the keys as they were.
- Kitty encodes Alt+Shift+letter as CSI u even for programs that never asked: forward ESC and
  the capital. Kitty's `foreground_processes` is empty for a tmux client (it splits on the
  space in `tmux: client`), so the kitten reads the foreground group itself.
- A launch into the default terminal waits up to 15 s while its plugin is configured but not
  serving; listings and other lookups never wait.
- A terminal plugin restarting must not read as agents moving or ending.
- Managed tmux panes start with the desktop's display, never the SSH variables a phone's
  attach left.
- tmux commands never target an agent outside tmux; a process naming another tmux server
  uses no tmux; no key names a tmux socket.

### OSC 7501 under tmux

- tmux drops it, so each pane with no pipe is piped (`pipe-pane -O -o`) to
  `vendetta-terminal-tmux tap`, which hands the descriptor to the plugin and exits once it is taken. New panes
  are piped by server hooks (`[112]`, removed as it ends); panes are listed only on a pipe
  change, a new server, or every 30 s, never polled fast.
- The tap socket ends `.taps`: a `.sock` there would be probed as a terminal.
- Never replace or close a pipe the owner set. The plugin lists its pipes in
  `$STATE/tmux/program-pipes.json`, never a pane option (setting one redraws every client),
  closes them as it ends, and replaces one an earlier plugin left.
- Never answer the `OSC 7501 ; ?` probe through pane input. A program is listed only while its
  reporting process runs and is no shell, and never where a harness's agent is.

### tmux tab labels

- Opt-in (`[plugins.terminal-tmux] tab_labels`), independent of the HUD or desktop. Publish
  only the owned per-window `@vendetta-tab-label`; keep names, automatic renaming, layouts,
  bindings, and theme formats. Clear labels when agents exit or monitoring stops.
- Dedupe linked panes; show several agents in pane order. Keep title text literal; set
  Vendetta's text foreground explicitly after colored icons (tmux's default foreground may be a
  tab-number or separator color); keep the theme's active and inactive backgrounds.

## Validation

- Never use the owner's desktop: shortcuts tests use `tests/stand_in_hyprland.py` or a
  stand-in Mac app; Kitty tests isolate `XDG_CONFIG_HOME` and run an owned
  `--start-as=hidden` Kitty (needs a Wayland or X11 display, not a lit monitor).
- `tests/kitty_input.py --to unix:/path/to/kitty.sock` (add `--socket` for a tmux server)
  needs an owned hidden Kitty loading only `integrations/kitty.conf`, launched with `TMUX` and
  `KITTY_*` unset: with the Kitty plugin's file loaded, Kitty takes the keys itself. Injecting
  encoded bytes alone does not verify key handling.
