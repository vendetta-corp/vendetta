# Configuration

## Configuration

`~/.config/vendetta/config.toml` holds every setting; the chooser, `vendetta tui`, reads its `[tui]` table each time it opens and says there what is wrong with it. Missing fields use defaults. [config.example.toml](../config.example.toml)
lists the settings. Use `--config PATH`, before any subcommand, for another file.
`XDG_CONFIG_HOME` and `XDG_STATE_HOME` move the config and state directories.

The worker applies the file about a second after you save it. A plugin turned on or
off starts or stops; a plugin whose table changed restarts, except for a change to the
`keys` of a terminal plugin or `[plugins.shortcuts]`, which they bind again themselves, and a change to `[master]`
or `icons` restarts every plugin. Everything else applies without a restart, except a
new `[plugins.terminal-tmux] socket` or `[person]`: the worker then restarts itself and
says so in its log. A file with an error changes nothing: the worker keeps the last
good config, logs the error, and sends you an alert.

```sh
vendetta config check    # parse and validate the file without applying it
vendetta config reload   # apply it now and print what changed
```

```toml
icons = "auto"         # auto, nerd, text; shared with the HUD

[tui]
start = "switcher"     # switcher or chats; --chats overrides
exit_on_jump = true    # false: a jump shows the agent and the chooser stays open
profile = "picker"     # [tui.profiles.NAME] applied over [tui]; --profile overrides
view = "agents"        # all, agents, or a provider's id: codex, omp, claude, ...
focus = "tree"         # tree (the projects, in the projects view) or history (--focus overrides)
expand = "tabs"        # sessions, tabs, panes
sort = "activity"      # activity, name, status
confirm_jumps = true   # hints select; Enter opens
relative_jumps = true  # hints count from the selection
large_icons = true     # two-column provider badges via Kitty graphics
refresh_ms = 1000
chat_width = 0         # an open chat's widest, centered; 0 is the panel's width

[tui.compact]
mode = "auto"          # auto, always, never
width_threshold = 100
height_threshold = 24

[tui.preview]
enabled = true         # v shows or hides it
fps = 30               # 1–60
min_width = 120        # hidden on narrower terminals
show = "terminal"      # terminal or chat: what it shows of the agent first; Alt+v switches

[tui.profiles.picker]  # any [tui] keys, over [tui]

[tui.profiles.chats]
exit_on_jump = false
preview.show = "chat"

[tui.layout]
columns = [
  { width = 45, panels = ["projects 40%", "agents"] },
  { panels = ["history 40%", "preview"] },
]
```

`[tui.layout]` places and sizes the chooser's panels; see [Layout](chooser.md#layout).
`[tui.profiles.NAME]` overrides `[tui]` for one way of opening the chooser; see
[Profiles](chooser.md#profiles). `vendetta config check` checks `[tui]` and every profile.
`[auto_delete]` deletes stopped conversations after a while, except those you keep;
see [Auto-delete](chooser.md#auto-delete).
`[teams] remind_after` (default `"15m"`) reminds a manager, once, of a member's
finished turn, question, or error it was told of in a team update and has not acted
on since: no prompt, answer, rename, release, or deletion of that member from it, and
no prompt from you. Each level of nested teams is reminded the same way. Use a
duration such as `"15m"`, `"1h"`, or `"30s"`; `"off"` or `"0"` turns reminders off.
`[sandboxes]` runs listed projects' agents in sandboxes, here or on the SSH hosts
`[hosts.NAME]` names; see [Sandboxes](sandboxes.md). `[worker] tags` are this
host's tags as a [place](projects.md#places). `[coordinator] url`, which
`vendetta coordinator join` writes, links this worker to a
[coordinator](coordinator.md), and `[updates] release_keys` lists the keys of releases it
installs besides its own.

`icons = "auto"` checks the installed fonts per glyph. Use `nerd` or `text` when
your terminal runs on another host.

`[harnesses.ID]` sets how this host launches each harness: `command` is the
program it runs, then leading arguments (`command = ["claude1"]`; unset, the id on
`PATH`), beside `args`, `env`, `models`, and `team`; see
[Launch arguments](agents.md#launch-arguments). Each worker reads its own, so two
hosts may run the same harness through different programs.

`[launch] terminal` chooses the terminal agents go to, and each terminal plugin's `keys` table which keys open
things in your [terminals](terminals.md). `[plugins.<name>]` tables turn on [plugins](plugins.md), whose guides list their settings.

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
preview_chat = ["Alt+v"]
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
chats = ["Ctrl+g"]
open_chat = ["o"]
settings = [","]
mark_read = ["Alt+r"]
mark_all_read = ["Alt+R"]
next_waiting = ["Alt+Shift+Down"]
previous_waiting = ["Alt+Shift+Up"]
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
interrupt = ["Ctrl+x"]
filter = ["f"]
switch = ["t"]
```

### Chat shortcuts

The Chats view's keys, and the switcher's chat (Alt+v), go under `[tui.keys.chat]` by
the action names its `?` lists. A letter's case is its Shift, and Mod is Ctrl. Moving
through a chat acts only outside the message box, so a key the box uses for editing,
such as Ctrl+U, keeps that meaning while you type. A key another chat action already
takes is refused, and so is 1–9. Help and the footer show your bindings, and
`[tui.profiles.NAME]` may set its own.

| Action | Moves | Default |
|---|---|---|
| `scrollUp`, `scrollDown` | a page | PageUp, PageDown |
| `halfPageUp`, `halfPageDown` | half a page | none |
| `lineUp`, `lineDown` | a line | none |
| `top`, `bottom` | to the oldest or newest message | Home, End |
| `selectPrevious`, `selectNext` | to the previous or next message | Up and k, Down and j |

Scroll half a page with Ctrl+U and Ctrl+D:

```toml
[tui.keys.chat]
halfPageUp = ["Ctrl+u"]
halfPageDown = ["Ctrl+d"]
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
  places each in its tmux pane; agents outside tmux are grouped by git project.
  An agent whose `XDG_STATE_HOME` or `HOME` names another Vendetta state directory
  is never listed, in any terminal, and neither is a Kitty started that way.
- **Status:** integrations write small status records to `~/.local/state/vendetta`.
  A record counts only while its process is alive with the same provider and start
  time, so a reused PID never inherits stale state. Native bridges' sockets live there
  too, so the worker warns at start when `XDG_STATE_HOME` is too long for a Unix
  socket path, and says how long it may be. A helper that cannot run logs why to
  `native-failures.log` there, and the worker repeats each line in its own log.
- **Transcript status:** a harness whose agents' status is their transcript, as Codex's,
  reads it from there when no hook reports it.
- **Quiet agents:** an agent never becomes idle just because it has gone quiet.
- **Usage limits:** an agent whose turn ended on its provider's usage limit reads
  *limited*, with when the limit resets where its harness knows (Claude's and Codex's
  plan windows; omp's errors name none), and idle again once that time has passed. You
  get one alert when it happens. `[harnesses] resume_after_limit = true` has the worker
  prompt it to continue a minute after the reset, once, if it is still waiting there.
- **Restart:** Restart in the apps and the chooser, or `vendetta agent restart KEY
  [--force]`, stops an agent and resumes its conversation on the harness version
  installed now, in the same chat, team, and project; messages it had queued are sent
  again. It waits for a running turn unless forced. An agent on an older version shows
  "Claude 2.1.330 · update available"; `[harnesses] restart_stale_when_idle = true`
  restarts one idle for 10 minutes.
- **Login expired:** a Claude agent whose login was refused reads *Login expired*. When
  another session has renewed the shared login since it started, the worker restarts it
  once and sends the refused message again, with a note in its chat; otherwise sign in
  with `/login`.

`vendetta snapshot` prints the tmux panes and their agents as JSON. Its `source` field
shows where each state came from: `hook`, `extension`, `plugin`, `transcript`, or
`process`.

If an agent stays unknown, check that its hooks are trusted or its extension or
plugin is loaded. If a title looks wrong, compare it with
`tmux list-panes -a -F '#{pane_id} #{pane_title}'`. Agents outside tmux take their
title from the conversation, or else their project name.
