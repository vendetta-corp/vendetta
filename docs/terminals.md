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

## tmux

```toml
# ~/.config/muxscope/config.toml
[plugins.host-tmux]
# socket = "/tmp/tmux-1000/default"   # the tmux server; default: tmux's own
# tab_labels = true                   # title windows after the agents in them
# tab_label_width = 42                # longest title in a label, in columns
```

```sh
muxscope keys tmux > ~/.config/tmux/muxscope.conf
muxscope notify stop; muxscope notify start
```

```tmux
# ~/.tmux.conf
source-file ~/.config/tmux/muxscope.conf
```

Reload tmux. The worker runs `muxscope-host-tmux`, so tmux works while the worker runs.
Without the table, or with `enabled = false`, Muxscope sees no tmux. It uses one tmux
server, the one in `socket`. See
[tmux setup](install.md#tmux-setup) for recommended terminal settings.

With `tab_labels`, a window holding agents is titled after them, with their provider and
state icons. Show the label in your theme's window format, as
[integrations/tmux-tabs.conf](../integrations/tmux-tabs.conf) does.

## Kitty

```toml
# ~/.config/muxscope/config.toml
[launch]
host = "kitty"          # where agents go when nothing says otherwise

# For Kitty alone, leave out [plugins.host-tmux].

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

[plugins.host-tmux]
[plugins.host-kitty]
```

Generate both sets of bindings. Then:

- **On the desktop,** Kitty handles the keys, whether a window shows a shell, an agent, or
  tmux. The chooser floats over it without switching tabs.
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
