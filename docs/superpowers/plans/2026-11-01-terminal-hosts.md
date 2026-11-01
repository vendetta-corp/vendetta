# Terminal Hosts Plan

**Goal:** tmux leaves the core. Kitty is a full alternative to tmux: the same chooser, keys, and way of working. Three setups work for every terminal and multiplexer: multiplexer only, terminal only, and terminal + multiplexer.

**Architecture:** Continues the [hostless core](2026-10-22-hostless-core.md). A terminal or multiplexer is a supervised plugin that provides a *host* (owns panes), a *viewport* (where the owner looks and keys land), or both. The setup is which plugins are enabled. No plugin names another. The core derives how viewports nest from process ancestry, never from environment variables, which tmux panes inherit stale.

## Decisions

| Question | Decision |
|---|---|
| Plugin boundary | Separate supervised processes |
| New agents | The host launched from, else `[launch] host` |
| Chooser key in a terminal showing a multiplexer | The terminal's floating popup; Enter drives that window's multiplexer client |
| A project in Kitty | One Kitty session per project, with an owned Agents tab |
| Chooser surface in Kitty | `kitten panel` popup, in Kitty alone and with tmux; overlay where panels do not work; never a temporary tab |
| Order | Kitty first, tmux last |

## Keys

The outermost local terminal with a plugin handles a key. It forwards only to a remote client (`ssh`, `mosh-client`) or an open chooser. Navigation keys ask the worker, which acts through the innermost layer. The multiplexer keeps its own bindings for SSH and terminals without a plugin. `muxscope keys tmux|kitty` writes the bindings from one action table to a file the owner includes; Muxscope never edits terminal config.

| Key | Action |
|---|---|
| Alt+S | Chooser |
| Alt+D | Chooser on history |
| Alt+W | Overview |
| Alt+Shift+A | Open Master |
| Alt+Shift+D | Previous agent |
| Alt+A | This project's Agents |

`[terminal_keys]` give a terminal tmux's way of moving among its own tabs, panes, and sessions. A multiplexer keeps its own bindings; the terminal forwards these keys to it.

## Host contract

Hosts declare capabilities; the chooser hides what a host lacks.

| Method | tmux | Kitty |
|---|---|---|
| `panes` | `list-panes -a` | `ls` |
| `screen`, `capture` | `capture-pane` | `get-text --ansi --add-cursor` |
| `input`, pinned | guarded `send-keys` | check and write in a kitten |
| `place` | project's Agents window | session's Agents tab, owned through `--var` |
| `viewports`, `show` | `list-clients`, `switch-client` | focused window, `focus-window` |
| `popup` | `display-popup` | `kitten panel`, else `launch --type=overlay` |
| `attach` | `tmux attach` argv | none |
| `labels` | `@muxscope-tab-label` | `set-tab-title` |
| `close` | `kill-*` | `close-*` |

A restarting host must not read as agents moving or exiting: the worker keeps the last placement, marks it unavailable, and refuses input. An in-flight launch is uncertain and never replayed.

## Accepted limits of Kitty

- Agents die with Kitty; no detach or SSH attach, only preview and pinned input.
- Needs a desktop: with Kitty alone, a launch without a display fails and says so.
- Does not report typing, so idle shutdown treats a focused window as in use.
- GNOME has no panels and X11 varies; the chooser falls back to an overlay.

## Spike results

Kitty 0.49.2 on Hyprland, in owned background tabs, a private tmux server, and panels that never took focus.

- `--when-focus-on cmdline:` matches only a window's root command, and `foreground_processes` is empty for tmux because Kitty's `/proc/PID/stat` parser splits on the space in `tmux: client`. A no-UI kitten reads `tcgetpgrp` and `/proc/PGRP/comm` itself.
- The routing decision took under 0.3 ms. `window.send_key` reached a process named `ssh` as `ESC s` and fired a real tmux client's `M-s` binding; a plain process received nothing.
- A kitten through `kitten @ kitten` wrote to the right process and refused a wrong pid or start time.
- `launch --add-to-session` made a session with no session file.
- The real chooser drew in a `layer=overlay` panel in 145 ms, closed cleanly, and left focus unchanged.
- `tmux capture-pane` takes about 1.6 ms, `kitten @ get-text` about 12 ms, and `kitten @ ls` about 27 ms, so the plugin holds a socket open.

Open: typing into a focused popup, which the spike could not test without taking the owner's focus. `launch --type=os-panel` rejects `--override`, so a tab bar costs a row; start the popup as `plugins/hud-kitty` does, with `kitten panel -o tab_bar_style=hidden`.

## Status

Phases 1 to 6 are built. `tests/kitty_host.py` runs Kitty alone and with tmux on an owned
hidden Kitty and tmux server. As built, `muxscope-host-tmux` is started on demand by the
process that needs it rather than by the worker, so nothing needs a worker to reach tmux.

Not done:

- Wire and state names such as `tmux_session_id`, `list_tmux_sessions`, `tmux_session`, and
  `--tmux-session` keep their names. Renaming them breaks saved schedules and history and
  every app build at once, needs the iOS app run on a simulator, and changes no behaviour.
- Typing into the floating panel has not run: testing it takes the owner's focus. Its
  overlay fallback is tested.
- Restoring an exited Kitty agent has no end-to-end test.
- `muxscope-hud-kitty` and `muxscope-tabs` still read tmux directly, so they need it;
  `[plugins.hud]` and `tab_labels` serve Kitty.
- Previous-agent recency is per host, not merged, since tmux records no times.

## Phases

Each phase passes the checks in `AGENTS.md` for what it touches and is committed before the next starts.

1. **Neutral core.** Host-neutral pane model; the chooser reads and acts only through the worker; the 28 raw `tmux.call` sites move behind the trait; the worker holds several hosts. `--socket` and `--client` become a detected viewport. Wire names such as `list_tmux_sessions` and `--tmux-session` are renamed without compatibility.
2. **Shortcuts.** The action table, `muxscope keys`, and the routing kitten. tmux behavior is unchanged.
3. **Host protocol.** Requests from the worker to a plugin, documented in `docs/protocol.md`; today plugins only ask.
4. **Kitty plugin.** `plugins/host-kitty`: every chooser operation on Kitty. One contract test suite runs against each host in all three setups.
5. **tmux plugin.** `crates/tmux` moves to `plugins/host-tmux`; tabs, HUD clicks, and dictation's focused agent move onto worker methods. The `tests/tmux_*.py` suites are the regression gate.
6. **Docs.** `docs/terminals.md` with the three setups and a capability table per terminal; the chooser's "Without tmux" section rewritten around hosts; README, `docs/install.md`, `docs/protocol.md`, the example config, `AGENTS.md`, and the `muxscope` skills updated.
