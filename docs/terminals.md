# Terminals

Vendetta works in three setups, with any supported terminal and multiplexer. The
chooser, its keys, the overview, and the apps are the same in all of them.

| Setup | What shows the chooser | Where agents run | Over SSH |
|---|---|---|---|
| [tmux](#tmux) | tmux's popup, in any terminal | tmux panes, which outlive the terminal | Works, with the same keys |
| [Kitty](#kitty) | A floating Kitty panel | Kitty windows, which close with Kitty | Run `vendetta tui` by hand; preview and type only |
| [Both](#kitty-and-tmux) | Kitty on the desktop, tmux over SSH | Your choice | Works, with the same keys |

Agents you start by hand stay where you started them, in any terminal. With no
supported terminal at all, Vendetta still lists them and controls them through their
native channels; see [Without a terminal](chooser.md#without-a-terminal).

## Shortcuts

No key is bound until you name it in a terminal plugin's `keys` table. The keys below are the
suggested ones:

| Key | Action |
|---|---|
| Alt+S | Chooser |
| Alt+D | Chooser on its history |
| Alt+W | [Overview](overview.md#overview) |
| Alt+Shift+A | Open the Master |
| Alt+Shift+D | Previous agent |
| Alt+A | This project's Agents |
| Alt+Z | This project's Agents side by side, or the one in focus alone |

In a project's Agents tab, Alt+Z shows every agent side by side, focus staying on the one
you were on, and again shows the one in focus alone: that one, or the one you moved to.
From another tab of the project it shows the Agents tab side by side. tmux zooms and
unzooms the pane; Kitty switches the tab between its stack layout and the one before.

Each terminal plugin binds the keys its `keys` table names in its terminal, and binds them again
whenever you or your coordinator's [shared settings](coordinator.md#shared-settings) change it,
with no restart:

```toml
[plugins.terminal-tmux.keys]
chooser = "alt+s"
history = "alt+d"
overview = "alt+w"
master = "alt+shift+a"
previous = "alt+shift+d"
agents = ""         # empty leaves it unbound
layout = "alt+z"

[plugins.terminal-kitty.keys]
chooser = "alt+s"   # and the same actions
```

Use the same key for an action in both if you run tmux inside Kitty or over SSH from it:
Kitty passes a key it does not handle to the tmux in front of it.

An action whose key the terminal doesn't have stays unbound. When two actions have the same
key, the lower one in the list above gets it. The worker's log names the action left out; a
key Kitty doesn't have is only in Kitty's own log.

## tmux

```toml
# ~/.config/vendetta/config.toml
[plugins.terminal-tmux]
# socket = "/tmp/tmux-1000/default"   # the tmux server; default: tmux's own
# tab_labels = true                   # title windows after the agents in them
# tab_label_width = 42                # longest title in a label, in columns
# program_status = true               # read OSC 7501 program status from pane output
```

The worker runs `vendetta-terminal-tmux`, so tmux works while the worker runs. Without the table, or with
`enabled = false`, Vendetta sees no tmux. It uses one tmux server, the one in `socket`.

The plugin writes the bindings to `~/.local/state/vendetta/tmux/vendetta.conf` and has the
server read it, again whenever the keys change or the server restarts; your `tmux.conf`
needs nothing. Leave Vendetta's keys out of it, or a reload of it brings back old ones.
While a key is bound, the plugin also sets the server's `extended-keys` to `on` with the
`csi-u` format, so apps can tell Shift+Enter from Enter, and hooks that record recently
focused panes for the previous-agent key. With no key bound it changes nothing in the
server.
If a bound Alt+S does nothing, check `tmux list-keys -T root M-s`, and the worker's log for
the keys table. For a prefix binding, copy a line of `vendetta.conf` into `tmux.conf` as
`bind-key s ...`. A chooser started in another tmux server says so instead of opening.

Recommended settings for `tmux.conf`:

```tmux
set -g default-terminal "tmux-256color"
set -as terminal-features ',xterm-kitty:RGB'  # if Kitty true color isn't detected
set -g allow-passthrough on                   # large provider badges in Kitty
set -sg escape-time 50
```

Over a slow connection, such as SSH from a phone, the terminal's replies to tmux arrive in
pieces, and a very short `escape-time` makes tmux type them into the pane as text like
`?62;22c`. 50 ms avoids this; lower it only for purely local use.

With tmux in Kitty, and without the [Kitty plugin](#kitty), add `integrations/kitty.conf` to
`kitty.conf` for Shift+Enter, and for Alt keys that keep working under non-Latin keyboard
layouts:

```kitty
map shift+enter send_text normal,application \x1b[13;2u
map --allow-fallback=shifted,ascii alt+shift+a send_text all \x1bA
map --allow-fallback=shifted,ascii alt+a send_text all \x1ba
```

The Kitty plugin's own file replaces it.

With `tab_labels`, a window holding agents is titled after them, with their provider and
state icons. Show the label in your theme's window format, as
[integrations/tmux-tabs.conf](../integrations/tmux-tabs.conf) does.

## Program status

A program with no Vendetta harness that reports its own status with OSC 7501 (the
Program Status Protocol: `idle`, `working`, `done`, `blocked`, `error`) is listed as an
agent while it runs, titled by its `title`, else its `app`, with its `msg` as the detail.
`blocked` reads as approval, a question, or waiting for you, by its `kind`. Such an agent
shows its state only: Vendetta sends it no prompts or answers. A pane whose agent has a
harness shows that harness's status instead, and a harness's own process (omp reports
OSC 7501 too) is never listed as a program, even as it starts or stops.

Kitty 0.50 or later keeps these records itself. tmux drops them, so with
`program_status` the tmux plugin pipes each pane's output to itself (`pipe-pane -O`) and
reads them there, with server hooks that pipe each new pane as tmux makes it; a pane you
already pipe keeps your pipe and is not read, and the plugin's pipes and hooks go when it stops.

## Kitty

```toml
# ~/.config/vendetta/config.toml
[launch]
terminal = "kitty"      # where agents go when nothing says otherwise

# For Kitty alone, leave out [plugins.terminal-tmux].

[plugins.terminal-kitty]
# tab_labels = true     # title tabs after the agents in them, until the plugin stops
# popup = "auto"        # "panel" or "overlay"
# sockets = ["unix:/tmp/kitty.sock"]   # found automatically on Linux (not a Kitty of another state directory); required on macOS
```

The plugin writes the bindings to
`~/.local/state/vendetta/kitty/vendetta.conf`, adds a line including it at the end of
`kitty.conf` if none does, and has every running Kitty reload its config whenever the keys
change. The file sets `allow_remote_control socket-only`. The plugin also needs a socket:
set `listen_on` in `kitty.conf` unless it does, and restart Kitty once.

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
- **Over SSH**, run `vendetta tui` by hand. **Shift+Enter** types into a Kitty agent's preview;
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
terminal = "tmux"   # keeps unattended agents alive, and reachable over SSH

[plugins.terminal-tmux]
[plugins.terminal-kitty]
```

Generate both sets of bindings. Then:

- **On the desktop,** Kitty handles the keys, whether a window shows a shell, an agent, or
  tmux. The chooser floats over it without switching tabs.
- **Enter** shows the agent wherever it runs: through the tmux client in that window, else
  through another window's client, which comes forward, else in a new tab attached to tmux.
- **In an SSH session,** Kitty passes the keys through to the remote host.
- **From a phone or any other terminal,** tmux handles the keys as usual.
- **`n`** starts an agent in whichever terminal you opened the chooser through. Schedules,
  messaging, and the Master use `[launch] terminal`.

The tree groups by project, so one project can show tmux panes and Kitty windows together.

## Anywhere on the desktop

On Hyprland and macOS, the shortcuts plugin gives keys across the desktop to actions.
Vendetta and its plugins offer actions by name, and the table names the ones you want,
with their keys:

```toml
[plugins.shortcuts]
[plugins.shortcuts.keys]
"vendetta:chooser" = "alt+s"
"vendetta:history" = "alt+d"
"vendetta:overview" = "alt+w"
"vendetta:master" = "alt+shift+a"
"vendetta:previous" = "alt+shift+d"
"vendetta:agents" = "alt+a"
"vendetta:layout" = "alt+z"
"dictation:toggle" = "super+d"
```

| Actions | Offered by | What they do |
|---|---|---|
| `vendetta:chooser`, `history`, `overview`, `master`, `previous`, `agents`, `layout` | Vendetta | Act where you are |
| `kitty:` and the same seven | The Kitty plugin | Always in Kitty |
| `dictation:toggle`, `master`, `cancel`, `retry` | [Dictation](voice.md#dictation) | `cancel` only while recording, `retry` while a failed dictation is kept |
| `hud-kitty:toggle`, `start`, `stop` | [Kitty HUD](hud.md#kitty-hud-hyprland) | Show or close the panel |

A `vendetta:` key does what the focused window would do with it. In a Kitty with its terminal
plugin, it is Kitty's own key: the chooser opens over the terminal, and a connection to
another host or an open chooser gets the key. In another terminal running tmux, it
opens tmux's popup on that client. Anywhere else, the chooser floats over the focused
window, and the agent you open comes forward wherever it runs. A `kitty:` key acts in the
focused Kitty, else floats the chooser through Kitty or opens in the Kitty you used last.

A key is bound only while its action is offered, so `dictation:cancel` takes Escape only
during a recording; a name nothing offers is noted in the worker's log. A key set for two
actions is refused, keeping the keys as they were. The desktop takes these keys from every
window, so terminals no longer see them. A change applies within a second, and the keys end
with the plugin: Hyprland drops them if it dies.

The plugin also brings windows forward for the rest of Vendetta: a HUD click, a
`vendetta://` link, or the chooser opening an agent outside tmux and Kitty. Without it,
those still switch the terminal to the agent, but leave its window where it is.

On Linux the keys need Hyprland with its Lua config (`hl.bind`), as in 0.57. On any other
desktop, or while no Hyprland runs, `vendetta notify status` shows the plugin as
`unavailable` and the worker's log says why; the keys are bound once Hyprland starts.

On macOS the [Vendetta app](../plugins/dictation-macos/README.md) holds the keys as global
hotkeys while it runs, and tells the plugin which app was in front as one was pressed. The
chooser floats through Kitty's panel, so a key outside a terminal needs Kitty running.
`platform = "macos"` or `"hyprland"` names the desktop; it is found on its own.

## Other terminals

| Terminal | Status |
|---|---|
| tmux, Kitty | Supported |
| Zellij, WezTerm | Not yet; their command lines offer what a terminal plugin needs |
| Ghostty, Alacritty, foot, others | Run tmux inside them, or use [`[launch] window`](chooser.md#without-a-terminal) |

A new terminal or multiplexer is a program named `vendetta-terminal-NAME`. See
[Writing a terminal plugin](plugin-authoring.md#writing-a-terminal-plugin).
