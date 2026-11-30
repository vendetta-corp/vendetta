# Configuration

## Configuration

`~/.config/vendetta/config.toml` holds every setting; the chooser, `vendetta tui`, reads its `[tui]` table each time it opens and says there what is wrong with it. Missing fields use defaults. [config.example.toml](../config.example.toml)
lists the settings. Use `--config PATH`, before any subcommand, for another file.
`XDG_CONFIG_HOME` and `XDG_STATE_HOME` move the config and state directories.

The worker applies the file about a second after you save it. A plugin turned on or
off starts or stops; a plugin whose table changed restarts, except for a change to the
`keys` of a host or `[plugins.shortcuts]`, which they bind again themselves, and a change to `[master]`
or `icons` restarts every plugin. Everything else applies without a restart, except a
new `[plugins.host-tmux] socket` or `[person]`: the worker then restarts itself and
says so in its log. A file with an error changes nothing: the worker keeps the last
good config, logs the error, and sends you an alert.

```sh
vendetta config check    # parse and validate the file without applying it
vendetta config reload   # apply it now and print what changed
```

```toml
icons = "auto"         # auto, nerd, text; shared with the HUD

[tui]
view = "agents"        # all, agents, or a provider's id: codex, omp, claude, ...
focus = "tree"         # tree (the projects, in the projects view) or history (--focus overrides)
expand = "tabs"        # sessions, tabs, panes
sort = "activity"      # activity, name, status
confirm_jumps = true   # hints select; Enter opens
relative_jumps = true  # hints count from the selection
large_icons = true     # two-column provider badges via Kitty graphics
refresh_ms = 1000

[tui.compact]
mode = "auto"          # auto, always, never
width_threshold = 100
height_threshold = 24

[tui.preview]
enabled = true         # v shows or hides it
fps = 30               # 1–60
min_width = 120        # hidden on narrower terminals

[tui.layout]
columns = [
  { width = 45, panels = ["projects 40%", "agents"] },
  { panels = ["history 40%", "preview"] },
]
```

`[tui.layout]` places and sizes the chooser's panels; see [Layout](chooser.md#layout).
`[auto_delete]` deletes stopped conversations after a while, except those you keep;
see [Auto-delete](chooser.md#auto-delete).
`[teams] remind_after` (default `"15m"`) reminds a manager, once, of a member's
finished turn, question, or error it was told of in a team update and has not acted
on since: no prompt, answer, rename, release, or deletion of that member from it, and
no prompt from you. Each level of nested teams is reminded the same way. Use a
duration such as `"15m"`, `"1h"`, or `"30s"`; `"off"` or `"0"` turns reminders off.
`[machines]` runs listed projects' agents in containers, here or on the boxes
`[machines.boxes.NAME]` names; see [Machines](machines.md). `[worker] tags` are this
computer's tags as a [place](projects.md#places). `[coordinator] url`, which
`vendetta coordinator join` writes, links this worker to a
[coordinator](coordinator.md), and `[updates] release_keys` lists the keys of releases it
installs besides its own.

`icons = "auto"` checks the installed fonts per glyph. Use `nerd` or `text` when
your terminal runs on another machine.

`[harnesses.ID]` sets how this computer launches each harness: `command` is the
program it runs, then leading arguments (`command = ["claude1"]`; unset, the id on
`PATH`), beside `args`, `env`, `models`, and `team`; see
[Launch arguments](agents.md#launch-arguments). Each worker reads its own, so two
computers may run the same harness through different programs.

`[launch] host` chooses where agents go, and each host's `keys` table which keys open
things in your [terminals](terminals.md). `[plugins.<name>]` tables turn on [plugins](plugins.md), whose guides list their settings.

On Linux with a systemd user session, each agent Vendetta starts runs in its own scope,
`vendetta-agent-*.scope`, so one runaway agent or test hits its own limits rather than
the machine's. The worker stops an agent's scope once the agent exits, ending whatever
it left running, `setsid` daemons included. `[launch.scope]` sets the limits:

```toml
[launch.scope]
enabled = true
cpu_weight = 50       # the desktop's apps have 100
io_weight = 50
tasks_max = 4096      # processes and threads
memory_high = "20%"   # of the machine's memory, or bytes such as "8G"
memory_max = "30%"    # the kernel kills inside the scope past this
```

Without systemd's user manager, and on macOS, agents start without a scope; the worker
logs why. Agents you start yourself are left alone.

### Custom shortcuts

Every action can be rebound under `[tui.keys]`. A binding replaces that action's whole
list, and `[]` unbinds it, except that `preview_exit` must keep a key. A key already
bound to another tree action is refused. Help and the footer show your bindings. The
overview's own keys may reuse a key only the tree takes, never one the overview
also takes.

Key names:

- literal characters;
- `Space`, `Enter`, `Esc`, `Tab`, `Backspace`, `Delete`, `Insert`, `Menu`;
- arrows, `Home`, `End`, `PageUp`, `PageDown`, `F1`–`F24`;
- any of these with `Ctrl+`, `Alt+`, or `Shift+`.

```toml
[tui.keys]
jump_digits = "0123456789"
jump_alphabet = "abcdefghijklmnopqrstuvwxyz"
down = ["Down", "j"]
up = ["Up", "k"]
collapse = ["Left", "h"]
expand = ["Right", "l"]
confirm = ["Enter"]
cancel = ["Esc"]
backspace = ["Backspace"]
next_project = ["Tab"]
previous_project = ["Shift+Tab"]
page_down = ["PageDown"]
page_up = ["PageUp"]
first = ["Home"]
last = ["End", "G"]
focus_history = ["g"]
expand_all = ["+", "="]
collapse_all = ["-"]
toggle_branch = ["Space"]
search = ["/"]
jump = ["f"]
other_place = ["'"]
help = ["?"]
preview = ["v"]
preview_enter = ["Shift+Enter"]
preview_exit = ["Alt+q"]
preview_up = ["Alt+Up"]
preview_down = ["Alt+Down"]
preview_left = ["Alt+Left"]
preview_right = ["Alt+Right"]
preview_follow = ["V"]
cycle_view = ["c"]
attention = ["!"]
exited = ["e"]
sort = ["O"]
reverse = ["r"]
tag = ["t"]
tag_all = ["T"]
clear_tags = ["Ctrl+t"]
clear_input = ["Ctrl+u"]
overview = ["w", "Alt+w"]
close = ["x"]
close_tagged = ["X"]
stop = ["S"]
rename = ["R"]
absorb = ["m"]
release = ["M"]
mute = ["d"]
keep = ["P"]
team_choice = ["E"]
trust = ["A"]
native = ["b"]
schedule = ["s"]
tasks = ["p"]
calendar = ["C"]
new_agent = ["n"]
new_session = ["N"]
focus_master = ["Alt+A"]
quit = ["q"]
abort = ["Ctrl+c"]
# The overview's own
prompt = ["i"]
project_color = ["c"]
actions = ["a", "Menu", "Shift+F10"]
open_chat = ["o"]
interrupt = []
filter = ["f"]
switch = ["t"]
```

## Secrets

A credential may come from your password manager through the worker, wherever a plugin
takes `{ env }` or `{ command }`:

```toml
[plugins.telegram]
token = { secret = "pass://Vendetta/Telegram bot" }   # SCHEME://VAULT/ITEM[/FIELD]
secret_approvals = true            # approval cards here; [plugins.discord] takes it too

[secrets]
agent_vaults = ["pass://Agents"]   # vaults agents see; "pass://*" for all; none by default
yolo = false                       # grant agents' requests without asking
approvals = { telegram = true, discord = true }   # the apps' switch, per platform

[[secrets.allow]]                  # agents read without asking
item = "pass://Agents/GitHub PAT"
projects = ["vendetta"]            # every project when absent
```

A new or changed `{ secret }` reference, a changed `command` of a table holding one, a
looser `[secrets]`, and a provider other than Vendetta's Proton Pass plugin apply once you
confirm them; tightening applies at once. The worker alerts you when something waits.

Telegram and Discord show agents' approval cards unless their table sets
`secret_approvals = false` or `approvals` turns that platform off (Settings writes the same
switch); off in either wins. Both default to on.

```sh
vendetta secret confirm       # review and confirm
vendetta secret status        # providers and the vaults agents see (*)
vendetta secret requests      # agents' requests waiting; decide with `vendetta secret decide`
vendetta secret grants        # grants in force; end one with `vendetta secret revoke`
vendetta secret audit         # what was read, asked, and decided
```

## How status is detected

- **Discovery:** agents are found among your processes by the rules each harness
  declares (its plugin's, [Plugins](plugins.md#writing-a-harness)). Process ancestry
  places each in its tmux pane; agents outside tmux are grouped by git project,
  unless their `XDG_STATE_HOME` or `HOME` names another Vendetta state directory.
- **Status:** integrations write small status records to `~/.local/state/vendetta`.
  A record counts only while its process is alive with the same provider and start
  time, so a reused PID never inherits stale state. Native bridges' sockets live there
  too, so the worker warns at start when `XDG_STATE_HOME` is too long for a Unix
  socket path, and says how long it may be. A helper that cannot run logs why to
  `native-failures.log` there, and the worker repeats each line in its own log.
- **Transcript status:** a harness whose agents' status is their transcript, as Codex's,
  reads it from there when no hook reports it.
- **Quiet agents:** an agent never becomes idle just because it has gone quiet.

`vendetta snapshot` prints the tmux panes and their agents as JSON. Its `source` field
shows where each state came from: `hook`, `extension`, `plugin`, `transcript`, or
`process`.

If an agent stays unknown, check that its hooks are trusted or its extension or
plugin is loaded. If a title looks wrong, compare it with
`tmux list-panes -a -F '#{pane_id} #{pane_title}'`. Agents outside tmux take their
title from the conversation, or else their project name.
