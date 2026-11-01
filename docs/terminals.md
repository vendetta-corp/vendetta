# Terminals

Muxscope works in three setups, with any supported terminal and multiplexer. The
chooser, its keys, the overview, and the apps are the same in all of them.

| Setup | What shows the chooser | Where agents run | Over SSH |
|---|---|---|---|
| [tmux](#tmux) | tmux's popup, in any terminal | tmux panes, which outlive the terminal | Works, with the same keys |
| [Kitty](#kitty) | A floating Kitty panel | Kitty windows, which close with Kitty | Run `muxscope` by hand; preview and type only |
| [Both](#kitty-and-tmux) | Kitty on the desktop, tmux over SSH | Your choice | Works, with the same keys |

Agents you start by hand stay where you started them, in any terminal. With no
supported terminal at all, Muxscope still lists them and controls them through their
native channels; see [Without a host](chooser.md#without-a-host).

## Shortcuts

| Key | Action |
|---|---|
| Alt+S | Chooser |
| Alt+D | Chooser on its history |
| Alt+W | [Overview](overview.md#overview) |
| Alt+Shift+A | Open the Master |
| Alt+Shift+D | Previous agent |
| Alt+A | This project's Agents |

`muxscope keys tmux` and `muxscope keys kitty` print the bindings. Change a key in one
place, then regenerate:

```toml
[global_keys]
chooser = "alt+s"
agents = ""         # empty leaves it unbound
```

A terminal also gets tmux's way of moving around, for its own tabs, panes, and sessions. With
a multiplexer or another machine in front, these keys go to it instead.

| Key | Action | | Key after the prefix (Ctrl+A) | Action |
|---|---|---|---|---|
| Alt+1 to Alt+9 | Tab by number, beside Agents | | `1` to `9` | Tab by number |
| Alt+H, Alt+L | Previous, next tab | | `n`, `c` | New tab here |
| Alt+Shift+H/J/K/L | Pane left, down, up, right | | `w`, `x` | Close tab, pane |
| Alt+Shift+S | Previous session | | `-`, `\` | Split down, right |
| Alt+T | New session | | `h` `j` `k` `l` | Pane left, down, up, right |
| | | | Shift+`H` `J` `K` `L` | Resize |
| | | | `p`, `;`, `o` | Last tab, last pane, next pane |
| | | | `z`, `,` | Zoom, rename tab |
| | | | Shift+`C`, `s` | Close session, list sessions |
| | | | `v`, `[` | Scrollback |
| | | | Shift+`R` | Reload the terminal's config |
| | | | Ctrl+A | Send Ctrl+A |

Number, pane, resize, and `p` keys repeat without the prefix for two seconds, as with
tmux's `bind -r`. tmux keeps its own bindings, so match them here if yours differ. Each table
replaces the default whole:

```toml
[terminal_keys]
prefix = "ctrl+a"       # empty leaves the prefix table out
direct = { "alt+h" = "tab-previous", "alt+l" = "tab-next" }
prefixed = { n = "tab-new", minus = "split-down" }
```

The actions are `tab-1` to `tab-9`, `tab-previous`, `tab-next`, `tab-last`, `tab-new`,
`tab-close`, `tab-rename`, `pane-left`, `pane-down`, `pane-up`, `pane-right`, `pane-next`,
`pane-last`, `pane-close`, `pane-zoom`, `resize-left`, `resize-down`, `resize-up`,
`resize-right`, `split-down`, `split-right`, `session-previous`, `session-new`,
`session-close`, `session-list`, `scrollback`, and `reload`.

## tmux

```sh
muxscope keys tmux > ~/.config/tmux/muxscope.conf
```

```tmux
# ~/.tmux.conf
source-file ~/.config/tmux/muxscope.conf
```

Reload tmux. There is nothing else to enable: Muxscope starts `muxscope-host-tmux` when
it needs it. See [tmux setup](install.md#tmux-setup) for recommended terminal settings.

## Kitty

```toml
# ~/.config/muxscope/config.toml
[launch]
host = "kitty"          # where agents go when nothing says otherwise

[plugins.host-kitty]
# tab_labels = true     # title tabs after the agents in them
# popup = "auto"        # "panel" or "overlay"
# sockets = ["unix:/tmp/kitty.sock"]   # found automatically on Linux; required on macOS
```

```sh
muxscope keys kitty > ~/.config/kitty/muxscope.conf
muxscope notify stop; muxscope notify start
```

```kitty
# ~/.config/kitty/kitty.conf
include muxscope.conf
```

Restart Kitty. The generated file sets `allow_remote_control socket-only`. The plugin also
needs a socket: uncomment its `listen_on` line unless your `kitty.conf` sets one. Include the
file last, so its keys replace any earlier mapping of them.

A project is a Kitty session, and its agents share an Agents tab in it. To show only the
current project's tabs:

```kitty
tab_bar_filter session:~ or session:^$
```

What differs from tmux:

- **Splits need Kitty's `splits` layout.** A split changes the tab to it, so if you set
  `enabled_layouts`, include `splits`. Include `stack` to zoom.
- **Detaching has no equivalent,** nor do tmux plugins' keys such as tmux-jump and floax.
- **Agents end when Kitty closes.** [History](chooser.md#activity-history) can restore
  their conversations, but not the processes. Nothing can detach from or attach to a
  Kitty window.
- **Launches need a desktop.** If Kitty isn't running, a schedule or the Master starts
  it. With no display, the launch fails and says so.
- **Over SSH**, run `muxscope` by hand. **Shift+Enter** types into a Kitty agent's preview;
  **Enter** can't bring a desktop window to you.
- **Sessions keep their names.** `R` renames tabs and windows, not sessions.
- **The chooser floats** on Hyprland and other compositors with layer-shell panels. On
  GNOME, and where panels don't work, it opens as an overlay on the current window, which
  is small in a split.
- **Idle shutdown** treats a focused window as in use, since Kitty doesn't report typing.

## Kitty and tmux

Enable both as above, and pick where agents go:

```toml
[launch]
host = "tmux"       # keeps unattended agents alive, and reachable over SSH

[plugins.host-kitty]
```

Generate both sets of bindings. Then:

- **On the desktop,** Kitty handles the keys, whether a window shows a shell, an agent, or
  tmux. The chooser floats over it without switching tabs.
- **Tabs, panes, and the prefix** go to tmux in a window showing it, and to Kitty elsewhere.
- **Enter** shows the agent wherever it runs: through the tmux client in that window, else
  through another window's client, which comes forward, else in a new tab attached to tmux.
- **In an SSH session,** Kitty passes the keys through to the remote machine.
- **From a phone or any other terminal,** tmux handles the keys as usual.
- **`n`** starts an agent in whichever host you opened the chooser through. Schedules,
  messaging, and the Master use `[launch] host`.

The tree groups by project, so one project can show tmux panes and Kitty windows together.

## Other terminals

| Terminal | Status |
|---|---|
| tmux, Kitty | Supported |
| Zellij, WezTerm | Not yet; their command lines offer what a host needs |
| Ghostty, Alacritty, foot, others | Run tmux inside them, or use [`[launch] terminal`](chooser.md#without-a-host) |

A new terminal or multiplexer is a program named `muxscope-host-NAME`. See
[Writing a host](plugins.md#writing-a-host).
