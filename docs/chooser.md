# The chooser

![The chooser: projects on the left with the selected project's agents beneath them, activity history top right, and a live preview below it](images/chooser.png)

The chooser is Vendetta's screen in your terminal. Press **Alt+s** in tmux or Kitty once
[its key is bound](terminals.md), or run `vendetta tui` in any terminal. It is a client of
the worker, as the apps are.

```sh
vendetta tui                   # in this terminal
vendetta tui --chats           # open on Chats
vendetta tui --host NAME       # open on Chats, connected to that computer of yours, or to `coordinator`
vendetta tui --overview        # open on the overview; leaving it closes the chooser
vendetta tui --focus history   # or tree
vendetta tui --profile NAME    # a [tui.profiles.NAME]
vendetta tui --picker          # as a picker: Enter on an agent goes to its pane ([tui] picker_enter)
vendetta tui popup             # a popup on the tmux client the binding names
vendetta tui check             # check [tui] and every profile
```

## The list

The projects are on the left, each with how many of its agents are waiting, working,
ready, and exited (`4 ▶  3 ○  5 ×`), and the selected project's agents beneath them:
pinned, then declared in its [`vendetta.toml`](project-file.md), then live, then other
tabs, then exited conversations, each group in the order the apps keep (newest first until
you move one). Exited conversations include the ended chats the apps list, however old and
wherever they ran (up to 2,000, while the app plugin runs); **e** hides them all. The
Master is always first, then **Chats**, which holds every chat outside a project, then
pinned projects, then the rest, the one with the newest agent first. A new message or a
change of state never moves a row; **O** cycles to sorting by activity, name, or status
instead.

**\*** pins the selected agent or project, or unpins it, on every device, and `⚲` marks it.
A pinned member stays beneath its manager, first among its team.
**Enter** or **→** moves into a project's agents and **←** back to the projects. Activity
history is top right, and a live preview of the selected agent below it.

A project is a repository: its checkouts and worktrees, here, in sandboxes, and on other
hosts, are one [project](projects.md). Its agents are listed beneath it whatever checkout
or worktree each runs in. Each agent's row ends with its folder and branch, such as `~/projects/api · main`, where the row has room.

**n** starts a new agent in the selected project; its **Place** (←/→) is Auto, where you have several
computers, until you set the project's default place, which it then is, or any other, each shown with its OS, tags, and checkout there
([Managed agents](agents.md)). **New GitHub run** makes a [runner](hosts.md#github-actions) first, by
the name you type or the project's; the name of a run already going puts the agent on it. The dialog
shows the steps while it is made, and if that fails, why: **Enter** tries the same run again. Its **Login**, after the harness, picks the login it runs on,
such as "Claude on the coordinator" or "omp's own login", starting on the default for that place.
A harness or login a [placement rule](configuration.md) denies on the place shows grayed with
the reason and cannot launch; changing the place moves such a pick to the allowed default.
A sandbox offers the harnesses it runs, on the login shared to it. A place or project that
goes away while the dialog is open stays picked, with the reason, and starts once it is back.
The models offered are the picked login's; **Model** and **Effort** start on what the agent would run with
anyway, by name: on Auto what most of your computers start with, and where none says, the first model the harness lists. A harness that lists no models, as OpenCode, has neither row. An exited chat with unread replies stays listed until you
read them, also with exited conversations hidden.

### Status icons

| Icon | Fallback | Color | Meaning |
| --- | --- | --- | --- |
| `nf-fa-play` | ▶ | Green | Working |
| `nf-fa-question` | ? | Yellow | Waiting for you: a question, or its next prompt (Claude Code shows blue for that) |
| `nf-md-shield_alert_outline` | ! | Red | Permission requested |
| `nf-fa-pause` | ○ | Blue | Ready: for its first prompt, for the next one on Claude Code, or after an interrupt |
| `nf-fa-circle_question` | ◇ | Gray | Found, but its state is unknown |
| `nf-fa-power_off` | × | Gray | Exited, ready to restore (in a project's counts) |

Beside the status:

| Icon | Fallback | Meaning |
| --- | --- | --- |
| `nf-md-pin` | ⚲ | Pinned (**\***) |
| `nf-fa-bell_slash` | ⊘ | [Muted](notifications.md#muted-agents) (**d**) |
| `nf-md-bookmark` | ※ | [Kept](agents.md#auto-delete) (**P**) |
| `nf-fa-hourglass_end` | ⧖ | [Ephemeral](agents.md#ephemeral-chats) |
| `nf-md-swap_horizontal` | ⇄ | Shared with you by another person |
| `nf-fa-share_alt` | ⇉ | Yours, shared with people; the preview names them |

Tabs and panes also show a provider badge: Codex a purple OpenAI, omp a teal pi, Claude
Code a peach sun, OpenCode a white code, Antigravity a blue rocket. Titles come from the
terminal title, so they stay live and searchable. `?` shows the legend.

### Managers

A [manager](master.md#managers) shows `[Manager]` before its name, with the agents it
manages beneath it, wherever they run; one from another project is named with its
project. A member of several managers is listed beneath each, with `↳ also` and the
others' names. Where a member is not beneath a manager (history, the overview, the
HUD), `↳` and its managers' names follow its name, as `↳ Lead, Docs +1`. A member in
none of its managers' projects is also listed where it runs; **'** moves between there
and its manager.

- Tag agents and press **n** for a new manager over them. With nothing tagged, **n** asks
  Agent or Manager. A manager needs tmux or Kitty.
- A new manager asks for its **Request**, optional, and its **Team model** and **Team
  effort** for the selected provider; **E** changes them later.
- Tag agents, select another, and press **m**: the selected agent manages them too.
- **M** takes the selected or tagged agents out of every team; on a manager, it dissolves
  its team.
- **Space** on a manager folds its team; folded, it shows how many it hides (`▸3`) and the
  icon of an approval or question among them.

### Shared projects

A sandbox project another [person](people.md) shares with you is listed under its own
row, the project and the sharer (`groceries · Ana`). Its preview is read-only; **Alt+v**
shows its chat. You can resume its conversations and start agents in it; stopping,
deleting, renaming, keeping, teams, and schedules stay with the sharer. When the
sharer's Vendetta can't be reached, its agents are dimmed and refuse input. People and
sharing are managed with `vendetta people` and `vendetta share`.

## Keys

| Key | Action |
| --- | --- |
| ↑/↓, j/k | Move |
| ←/→, h/l | Fold/unfold, move to parent/child; from the projects into a project's agents, and back |
| PageUp/PageDown, Home, End/G | A page, or the first or last row |
| Tab / Shift+Tab | Next / previous project |
| Enter | On a live agent, open its chat in the preview, or in Chats while the preview is hidden, ready to write; as a picker, go to its pane (`enter`, `picker_enter`). Restore an exited conversation; on a project, go into its agents |
| 0–9, aa, ab… | Select a row by its hint (Enter opens) |
| f | Hint mode |
| Ctrl+k | Jump to any agent, live or exited, or project by a few letters. Empty, the last ones you went to come first, so Ctrl+k Enter goes back |
| / | Search names, paths, commands, providers, and states, ignoring case and accents |
| Esc | Leave search; in a project's agents, back to the projects; else clear search and filters |
| c | Cycle the view: all, agents, each provider |
| ! | Only agents that need you |
| Alt+Shift+↓ / ↑ | The next / previous agent needing you, in any project: a question, an approval or a usage limit, then unread replies |
| U | The agents by state: Needs you (longest wait first), Review, Working, then Snoozed and Settled folded to one row each; muted agents are left out unless one waits on an approval (Enter opens or folds it); a row ends with `+added −removed` or `#pull request`, then its wait. Tab / Shift+Tab move between groups, Alt+. opens the agent's chat actions (snooze, settle), Enter opens an agent, `U` or Esc returns to the projects |
| K, or Space in the by-state list | Peek at the selected agent's question or approval and answer it in place: 1–9 pick an option, on an approval 1 allows once and 2 denies, one longer than the screen is opened instead; of several, the oldest shows, with how many more wait and how many of them in its terminal; Esc closes |
| t, then B | Select several agents (`t`), then allow their open approvals once, after a list of what each asks (an edit is opened instead); Enter confirms |
| e | Hide or show exited conversations; remembered |
| g | Switch focus between the tree and history |
| ' | Between a member's own project and its manager |
| n / N | New agent or manager / new ordinary tmux session |
| s | Schedules: a new one for the selection, or the selected schedule |
| p / C | Personal [tasks](tasks.md) / their week calendar |
| Ctrl+g | [Chats](#chats) |
| o | The selected agent's chat, in Chats |
| w, Alt+w | The [overview](overview.md) and the plugins' pages |
| Alt+r / Alt+Shift+R | Mark the selected agent's chat / every chat as read |
| v | Show or hide the preview |
| Shift+Enter, Alt+q | Type into the previewed terminal or chat / back to the list |
| Alt+v | The selected agent's chat or its terminal, in the preview |
| Alt+arrows, V | Scroll the preview / follow its cursor again |
| +, = / - / Space | Expand all / collapse all / toggle a branch, or a manager's team |
| O / r | Cycle sort: steady, activity, name, status / reverse |
| \* | Pin or unpin the selected agent or project |
| t / T / Ctrl+t | Tag a row / tag every visible row / clear tags |
| x / X | Close the selected / tagged after a confirmation listing everything affected; on an exited row, [delete](agents.md#keeping-and-deleting) it |
| S | Stop the selected or tagged agents; conversations stay restorable. One that does not exit reads "stopping 0:07"; 10 s after, S force stops it |
| Ctrl+r | [Restart](agents.md#restart) the selected agent on the installed build of its harness |
| H | Switch the selected agent between headless and a terminal; its conversation goes on |
| m / M | Manage the tagged agents / take agents out of their team |
| E | The selected manager's team model and effort |
| Y | Edit the selected project: name, colour, default place |
| A | Trust a project's [`vendetta.toml`](project-file.md), approve what it added, or stop trusting it |
| d | Mute or unmute the selected or tagged agents |
| P | Keep the selected or tagged conversations, or stop keeping them |
| R | Rename the selected agent for every client, or a session, tab, or pane title |
| Ctrl+u | Clear the text being typed |
| b | The terminal's own chooser |
| Alt+Shift+A | Select the Master |
| ? | Help |
| q, Ctrl+c | Quit |

Hints count from the selected row and only select; Enter opens. Hint letters skip command
keys. The mouse wheel scrolls the list or preview, and a click selects. Every key can be
[rebound](#settings).

## Chats

**Ctrl+g** shows your agents' chats as the apps show them: the Master first, then each
project's chats, with the open chat beside the list (replies show as they are written, with Claude
for now). Each row shows how long ago its chat
moved and its last words. The first time, the chooser pairs with the app plugin as a
device named "Terminal on HOSTNAME". If the app plugin is off or restarting, Chats says so
and tries again; Ctrl+r tries at once.

Chats connects to the [coordinator](coordinator.md) when it runs an app, else to this
computer, and its top line says which. **Ctrl+t** lists what it can connect to: the
coordinator first, then this computer and your others. What you pick is remembered for the
next time; `vendetta tui --host NAME` connects to another one that time only. If it can't be
reached, Chats says so and lists the others, and keeps trying it until you pick another; if it
refuses this terminal, pick it again to retry. A message is kept, with its files, until Chats has seen it arrive: written while the server is away
it waits, and it goes, or goes again, when that answers and Chats is on it, the next time you open the chooser
too. It runs once. One that failed stays, with **Send again**, until you discard it. The agents list,
panes, new agents, tasks, schedules, and pages stay this computer's, and say so while Chats
is on another computer.

In the list:

| Key | Action |
| --- | --- |
| Tab / Shift+Tab | The next / previous chat that needs you |
| Backspace, Alt+← | The chat you had open before |
| A number, Enter | Open a chat; Enter again to write |
| Ctrl+x | Interrupt a running turn, or stop an idle agent |
| F2 / Delete | Rename / delete |
| Ctrl+o | The agent's terminal pane; another worker's or a sandbox's: its screen, read-only |
| Alt+. | The chat's actions: snooze (an hour, tonight, tomorrow morning, or a time you type as `18:30` or `2026-12-24 09:00`), settle, and unsnooze or unsettle; pin, mute, keep, rename, move to another linked computer (idle or mid-turn, with **Move now** mid-turn and **Stay on NAME** while it waits or moves), picture, managers, usage, team model and effort, restart, plugins' items |
| g, then a letter | A plugin page, by the letter the web app gives it |
| Ctrl+t | Connect to the coordinator or another computer |
| n | New agent in the selected project, or a [group chat](groups.md) with **Type** at Group |

**A** puts **All chats** in the list's place: every chat with an agent, of any age, also one whose
agent is gone or left with `/clear`. Connected to the coordinator these are the chats of all your
computers, connected to one computer its own. `/` searches them by title, project or computer; a
number or Enter opens one to read, new messages come in while it is open, and Enter in it goes to
the live chat while there is one. While a computer can't be reached, its chats say as of when they
are shown. Ctrl+r tries again what couldn't be read; Esc, or A again, goes back. Nothing of them is
kept once the chooser closes.

In the message box:

| Key | Action |
| --- | --- |
| Enter / Ctrl+Enter | Send / queue for after the turn |
| Shift+Enter, Alt+Enter, Ctrl+J | New line |
| Q | The chat's queue: edit, reorder, remove, resume, send again what is not confirmed |
| B | What the agent runs in the background; Enter opens a job's command and latest output |
| @ | Name another agent (this project's first, in its order), an open task, an attachment (`@Photo 2`), or in a shared chat a person (a note only they see) |
| Up | In an empty box, what you sent before |
| Ctrl+V / Ctrl+F | Attach the clipboard's image or files / a file by path, Tab completing it |
| Ctrl+z / Ctrl+c | Undo / clear the box; again when empty, quit |
| Alt+e / Alt+Shift+E | The chat's full height / `$VISUAL` or `$EDITOR` |
| Esc | Drop a reply, then leave the box |

In a chat, a number answers the card on screen, a question's option or an approval's
button; a card out of sight is shown first, and one that just came takes no number for a
moment. An approval its card or the screen cuts opens in full, and Enter allows it at its
end. When an approval offers **Always allow**, **Alt+a** shows the rules it will save whole
before Enter confirms; when **Deny** or a plan's **Reject** takes words, pressing its number
asks for them first (optional). **Other / custom** puts your answer in the box under the question. Attachments show
as chips above the box (↑ picks one, Del removes it): photos up to 8 MiB, other files up
to 256 MiB. In Kitty, and tmux inside Kitty with passthrough on, photos show inline. A
draft stays with its chat across restarts. The box's top line ends with the agent's model,
its effort and how much of its context is used ("Opus 5.6 · high · 42%"), amber from 80%
and red from 95%; in a narrow terminal the effort goes first, then the model. **Usage & context** shows the model, context,
tokens, and plan limits; `m` and `e` there switch a running Claude or omp agent's model
and effort, and `l` restarts an agent on another login.

Reading: ↑/↓ select a message, PgUp/PgDn and the wheel scroll, End jumps to the newest.
`.` on a message lists what to do with it: copy its text, a code block, or a link, open a
link, read it in full, reply; on your own, **Send now** or **Cancel** while it waits, and
**Send again** (it says when it may run twice) or **Discard** when it failed; in a
[group](groups.md), what each agent was asked there. Shift+C copies at once. `f` finds words: `n` older, `N` newer, Esc closes.

## Preview

The preview mirrors the selected pane live, at 30 fps by default. An agent in its
project's Agents window is shown alone at the preview's size while no terminal shows that
window. **Shift+Enter** sends your keys, Ctrl+C, and pastes to that exact pane; Shift+Enter
or **Alt+q** returns. An agent in a sandbox, shared with you, or on another worker shows
its screen once a second, read-only. An agent in no terminal shows its chat.

**Alt+v** shows the selected agent's chat instead, with its message box, as Chats draws
it; a number answers its cards there too. A team update is a card with one row per member.
`[tui.preview] show = "chat"` shows the chat first.

## Activity history

History lists every live agent, running first, then exited conversations, newest first,
and the muted agents below a **Muted** line, in the same order; **g** focuses it. The order stays fixed while the chooser is open. A Claude whose Mod
stopped reporting reads unknown, with how long ("status stale for 3h").

- **Enter on an exited conversation** restores it in a fresh pane of its project's Agents
  tab: Codex, omp, Claude Code, and OpenCode, with the provider on `PATH` and its folder
  still there.
- **Enter on a project header** opens the project; a missing session is recreated with a
  shell in its folder.
- **x on an exited row** [deletes](agents.md#keeping-and-deleting) it; its files stay.
- **Enter on an ended chat older than the history**, in its project, opens its chat. A
  message there resumes it, if the worker it ran on is reachable and still has its saved
  conversation.
- **!** in history shows agents that asked for something: questions, approvals,
  completions, usage limits, and errors.

Journals live in `~/.local/state/vendetta/history`, and history lists the last seven days.
After that, each ended conversation keeps one record there while its transcript exists, so
the apps and `vendetta agent send` can still resume it. They hold states and target
metadata, never prompts, messages, or tool arguments.

## Without a terminal

[tmux and Kitty](terminals.md) are the terminals Vendetta reads, types into, and launches
in. It still finds agents in any other terminal and lists them under their project.

- **Enter** raises the agent's terminal window on Hyprland; the preview shows its details.
- Messaging, `vendetta agent`, questions, images, prompts to and interrupting Claude Code,
  omp, and OpenCode, Claude's slash commands, and stopping work as in tmux.
- Prompts to Codex and Antigravity, other providers' slash commands, and interrupting them type
  into the terminal, so they need tmux or Kitty.
- An agent inside a tmux server other than Vendetta's stays unlisted.

To start agents in a new terminal window, set the window command; the agent's command is
appended and `{cwd}` becomes its folder. The chooser's **n** outside every terminal, and
`vendetta agent create --placement terminal`, then use it. Schedules, messaging, and the
Master launch in the terminal `[launch] terminal` names, tmux by default.

```toml
[launch]
window = ["kitty", "--detach", "--directory", "{cwd}"]
```

## Settings

The chooser reads `[tui]` in `~/.config/vendetta/config.toml` each time it opens and says
there what is wrong with it; `vendetta tui check` checks it ahead. Missing keys keep these
defaults:

```toml
icons = "auto"         # auto, nerd, text; shared with the HUD

[tui]
start = "switcher"     # switcher or chats; --chats overrides
exit_on_jump = true    # false: a jump shows the agent and the chooser stays open
enter = "chat"         # Enter on an agent: chat (its chat in the preview) or pane (a jump)
picker_enter = "pane"  # the same as a picker (--picker, as the popup binding runs it)
# profile = "picker"   # [tui.profiles.NAME] applied over [tui]; --profile overrides
view = "agents"        # all, agents, or a provider's id: codex, omp, claude, ...
focus = "tree"         # tree or history; --focus overrides
expand = "tabs"        # sessions, tabs, panes
sort = "steady"        # steady (pinned, declared, live, exited; never moves on activity), activity, name, status
confirm_jumps = true   # hints select; Enter opens
relative_jumps = true  # hints count from the selection
large_icons = true     # two-column provider badges where the terminal draws images
refresh_ms = 1000
chat_width = 0         # an open chat's widest, at least 40, centered; 0 is the panel's width
show_live_diffs = true # collapsible diff cards for a running agent's file edits in chat

[tui.compact]
mode = "auto"          # auto, always, never
width_threshold = 100
height_threshold = 24

[tui.preview]
enabled = true         # v shows or hides it
fps = 30               # 1–60
min_width = 120        # hidden on narrower terminals
show = "terminal"      # terminal or chat first; Alt+v switches

[tui.history]
enabled = true
max_entries = 200      # 1–2000
events = ["started", "working", "input", "approval", "completed", "limited", "interrupted", "stopped", "error", "detected"]
```

### Layout

`[tui.layout]` places and sizes the panels. Columns run left to right, each stacking its
panels top to bottom; rows run top to bottom, each placing its panels side by side.
Sizes are percents: a column's width or a row's height of the chooser, and `"name N%"` of
its column or row. Panels without a size share the rest.

```toml
[tui.layout]
columns = [
  { width = 45, panels = ["projects 40%", "agents"] },
  { panels = ["history 40%", "preview"] },
]
# The tree with history beneath it, the preview on the right:
# columns = [{ panels = ["tree", "history"] }, { width = 40, panels = ["preview"] }]
# The preview along the bottom:
# rows = [{ panels = ["tree", "history 35%"] }, { height = 45, panels = ["preview"] }]
```

The panels are `projects` and `agents` together, or `tree`, every project's agents in one
list; `history`; and `preview`. Leave one out to hide it. A hidden panel gives its room to
the others. A layout that makes no sense is replaced by the default, and the header says
why.

Below 100 columns or 24 rows (`[tui.compact]`), the chooser hides the preview and shows
one list with history below; Shift+Enter still types into a terminal, on the whole
screen. It works down to 20×6, such as over SSH from a phone.

### Profiles

A profile is a set of `[tui]` settings for one way you open the chooser, such as a popup
you pick an agent from and a window that stays open on your chats. `[tui.profiles.NAME]`
holds any `[tui]` keys, tables merged key by key; `[tui] profile` names the default, and
`--profile NAME` picks another.

```toml
[tui]
profile = "picker"

[tui.profiles.picker]

[tui.profiles.chats]
exit_on_jump = false
enter = "pane"
preview.show = "chat"
```

With `exit_on_jump = false`, a jump shows the agent and the chooser stays; **q** and Esc
never close it, Ctrl+C does.

### Rebinding keys

Every action can be rebound under `[tui.keys]`. A binding replaces that action's whole
list, and `[]` unbinds it, except that `preview_exit` must keep a key. A key already bound
to another action is refused. The overview's own keys (from `prompt` on) may reuse a key
only the tree takes. Help and the footer show your bindings.

Key names: literal characters; `Space`, `Enter`, `Esc`, `Tab`, `Backspace`, `Delete`,
`Insert`, `Menu`; arrows, `Home`, `End`, `PageUp`, `PageDown`, `F1`–`F24`; any of these
with `Ctrl+`, `Alt+`, or `Shift+`. `jump_digits` (default `0123456789`) and
`jump_alphabet` (default `a`–`z`) set the hint characters.

```toml
[tui.keys]
new_agent = ["n", "Ctrl+n"]
native = []
```

| Action | Default | Action | Default |
| --- | --- | --- | --- |
| `down` | Down, j | `preview_down` | Alt+Down |
| `up` | Up, k | `preview_left` | Alt+Left |
| `collapse` | Left, h | `preview_right` | Alt+Right |
| `expand` | Right, l | `preview_follow` | V |
| `confirm` | Enter | `preview_chat` | Alt+v |
| `cancel` | Esc | `cycle_view` | c |
| `backspace` | Backspace | `attention` | ! |
| `clear_input` | Ctrl+u | `exited` | e |
| `next_project` | Tab | `sort` | O |
| `previous_project` | Shift+Tab | `reverse` | r |
| `page_down` | PageDown | `tag` | t |
| `page_up` | PageUp | `tag_all` | T |
| `first` | Home | `clear_tags` | Ctrl+t |
| `focus_history` | g | `close` | x |
| `focus_master` | Alt+A | `close_tagged` | X |
| `last` | End, G | `stop` | S |
| `expand_all` | +, = | `restart` | Ctrl+r |
| `collapse_all` | - | `rename` | R |
| `toggle_branch` | Space | `absorb` | m |
| `search` | / | `release` | M |
| `jump` | f | `mute` | d |
| `switcher` | Ctrl+k | `keep` | P |
| `other_place` | ' | `team_choice` | E |
| `help` | ? | `edit_project` | Y |
| `schedule` | s | `trust` | A |
| `tasks` | p | `native` | b |
| `calendar` | C | `quit` | q |
| `overview` | w, Alt+w | `abort` | Ctrl+c |
| `chats` | Ctrl+g | `prompt` | i |
| `actions` | a, Menu, Shift+F10 | `open_chat` | o |
| `mark_read` | Alt+r | `interrupt` | Ctrl+x |
| `mark_all_read` | Alt+R | `project_color` | c |
| `next_waiting` | Alt+Shift+Down | `filter` | f |
| `previous_waiting` | Alt+Shift+Up | `switch` | t |
| `by_state` | U | `peek` | K |
| `approve_tagged` | B | | |
| `new_agent` | n | `mark` | m |
| `new_session` | N | `send_marks` | M |
| `preview` | v | `go_to_page` | g |
| `preview_enter` | Shift+Enter | `next_file` | ] |
| `preview_exit` | Alt+q | `previous_file` | [ |
| `preview_up` | Alt+Up | `pin` | * |

The Chats view's keys go under `[tui.keys.chat]`, by the action names its `?` lists. A
letter's case is its Shift, and Mod is Ctrl. Moving through a chat acts only outside the
message box, so Ctrl+U still edits there. A key another chat action takes is refused, and
so is 1–9.

| Action | Does | Default |
|---|---|---|
| `overview`, `tasks`, `calendar`, `schedules` | Go to that screen | o, t, c, r |
| `master`, `chats`, `history` | Go to the Master, Chats, History | m, l, h |
| `tree`, `projects` | The Tree or Projects layout | u, p |
| `goToPage` | A plugin page: then its letter | g |
| `back` | Back | Backspace, Alt+Left |
| `searchChats` | Search chats | / |
| `switcher` | Jump to a chat by name | Ctrl+k |
| `toggleView` | Switcher or Chats | Ctrl+g |
| `newAgent`, `selectAgents` | New agent / select agents | n, x |
| `talkToMaster` | Talk to Master | v |
| `markAllRead`, `markRead` | Mark every chat / this chat as read | R, Alt+r |
| `nextChat`, `previousChat` | The next / previous chat | Alt+Down and J, Alt+Up and K |
| `moveUp`, `moveDown` | Move the chat up / down among its siblings: same manager, same group (pinned, declared, live, exited) | Shift+Up and Alt+k, Shift+Down and Alt+j |
| `alwaysAllow` | Always allow the approval on screen, after reading the rules it saves | Alt+a |
| `nextWaiting`, `previousWaiting` | The next / previous chat needing you | Alt+Shift+Down and Tab, Alt+Shift+Up and Shift+Tab |
| `focusComposer` | The message box | Enter |
| `sendDraft` | Send the draft from outside the box | Shift+Enter, Ctrl+s |
| `closeChat` | Close the chat | Esc |
| `chatActions` | The chat's actions | Alt+. |
| `openPane` | The chat's terminal pane | Ctrl+o |
| `connect` | Connect to the coordinator or another computer | Ctrl+t |
| `allChats` | All chats, to read; again, back | A |
| `stop` | Stop the agent; again, force stop | Ctrl+x |
| `queue` | The chat's queue | Q |
| `jobs` | What the agent runs in the background | B |
| `reply` | Reply to the selected message | y |
| `messageActions`, `copyMessage` | The message's actions / copy it | ., C |
| `findInChat` | Find in this chat | f |
| `attachFile`, `pasteImage` | Attach a file / the clipboard's image or files | Ctrl+f, Ctrl+v |
| `retryHistory` | Try again what failed: a new agent's start, reading a chat's messages, or Chats' link | Ctrl+r |
| `selectPrevious`, `selectNext` | The previous / next message | Up and k, Down and j |
| `scrollUp`, `scrollDown` | Scroll a page | PageUp, PageDown |
| `halfPageUp`, `halfPageDown` | Scroll half a page | none |
| `lineUp`, `lineDown` | Scroll a line | none |
| `top`, `bottom` | The oldest / newest message | Home, End |
| `cheatSheet` | The keys | ? |

```toml
[tui.keys.chat]
halfPageUp = ["Ctrl+u"]
halfPageDown = ["Ctrl+d"]
```
