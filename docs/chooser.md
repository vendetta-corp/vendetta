# The chooser

![The chooser: projects on the left with the selected project's agents beneath them, activity history top right, and a live preview below it](images/chooser.png)

## Using the chooser

Press **Alt+s** ([set it up](terminals.md)), or run `vendetta tui` in any terminal. Agents
outside every terminal are listed too (see [Without a terminal](#without-a-terminal)). tmux is the
server in [`[plugins.terminal-tmux]`](terminals.md#tmux).

The projects are on the left, each with how many of its agents are waiting, working,
ready, and exited (`4 ▶  3 ○  5 ×`), and the selected project's agents beneath them:
the live ones most recently active first, then other tabs, then exited conversations,
most recent first. Activity history is top right, and a live preview of the selected
agent below it; with no agent selected, history takes the whole column. **Enter** or **→** moves into a
project's agents and **←** back to the projects, where **Enter** returns to the agent
you last selected there. Enter on a project with nothing beneath it opens its
session. The project you opened the chooser from is selected, and it stays listed
even when it has no agents. The Master is always first, under its own header, then
**Chats**, which holds every other chat.

A project is a repository: its checkouts and worktrees, here, in sandboxes, and on other hosts, are
one project, whatever tmux session shows them. An agent outside every repository is under
**Chats**, whichever session it runs in. When its agents run in more than one
checkout, each checkout gets a row of its own beneath the project (its folder's name,
after the place's name when it is not this host), which **Enter** folds.
Each agent's row ends with its folder and branch, such as
`~/projects/api · main`, where the row has room: a narrow row shortens the folder from
its start, then leaves it out, and shows the branch whole or not at all.

**n** starts a new agent in the selected project. Its **Place** is the project's default
place; **←** and **→** pick another, each shown with its OS, its tags, and its checkout
there, or that a launch clones the repository there first, or why it cannot start there.
Elsewhere it starts in the same folder of that place's checkout.

[Arrange the panels](#layout) as you like, or list every project's agents in one
tree.

### Status icons

| Icon | Fallback | Color | Meaning |
| --- | --- | --- | --- |
| `nf-fa-play` | ▶ | Green | Working |
| `nf-fa-question` | ? | Yellow | Waiting for you: a question, or its next prompt (Claude Code shows blue for that) |
| `nf-md-shield_alert_outline` | ! | Red | Permission requested |
| `nf-fa-pause` | ○ | Blue | Ready: for its first prompt, for the next one on Claude Code, or after an interrupt |
| `nf-fa-circle_question` | ◇ | Gray | Found, but its state is unknown |
| `nf-fa-power_off` | × | Gray | Exited, ready to restore (in a project's counts) |

Project rows show one status icon per agent. Tabs and panes also show a provider
badge:

- Codex: purple OpenAI
- omp: teal pi
- Claude Code: peach sun
- OpenCode: white code
- Gemini: blue star

A [muted](notifications.md) agent shows `nf-fa-bell_slash` (fallback ⊘) beside its
status, in the tree, history, and the overview; **d** mutes or unmutes it. A
[kept](#auto-delete) conversation shows `nf-md-bookmark` (fallback ※); **P** keeps it or
stops keeping it. An [ephemeral](#auto-delete) one shows `nf-fa-hourglass_end`
(fallback ⧖).

Titles come from the terminal title, so Codex conversation names and omp titles
stay live and searchable. `?` shows the legend.

### Shared projects

What another person shares with you (see [people](people.md)), a whole
sandbox project, is listed under its own project row, the project and the sharer
(`groceries ⇄ Georgi`). Its agents show `nf-md-swap_horizontal` (fallback ⇄). Your own
shared projects and their agents show `nf-fa-share_alt` (fallback ⇉) with how many
people see them; the preview names them.

The preview shows a shared agent's screen, read-only; **Alt+v** shows its chat. Enter resumes a
shared project's ended conversations and **n** starts agents in it. Stopping,
deleting, renaming, keeping, teams, and schedules stay with the sharer; the chooser
says so and sends nothing. When the sharer's Vendetta cannot be reached, its agents
are dimmed and refuse input. Sharing and leaving a share are in the apps and
`vendetta share`.

**U** shows [People](people.md): Everyone, each person with a status dot and what they
have, their projects, and your sandbox projects. Select one for its Sharing list, with
where each item comes from, and a person's address and what fixing it takes. `a` lists
the row's actions, as the apps' People and Sharing have them. Add person follows the
setup to its Connect card: the address, a code, a QR code, and the invite; `c` copies
the address and `i` the invite. Fix their address opens or copies each step. With the
MCP gateway, MCP tools opens its page; Secrets opens the Secrets page. Moving a project
into a sandbox asks which host runs it, when you have hosts. Single passwords are found
as you type.

In the overview, a shared conversation's prompts are labeled with who sent them.

### Managers

A [manager](master.md#managers) shows `[Manager]` before its name, and the
agents it manages are listed beneath it, wherever they run; one from another project
is named with its project. A member of several managers is listed beneath each, with
`↳ also` and the others' names. When no manager's row is shown (its project folded,
filtered out, or exited), it stays where it runs. A member in none of its managers'
projects is also listed where it runs, with its own team beneath it, and **'** moves
between there and its manager.

Wherever a member is not beneath a manager (history, the overview, the
HUD, confirmations, or its own tab), `↳` and its managers' names follow its name: the
first two, then how many more, as `↳ Lead, Docs +1`, as in the apps. A
long name shortens first; both tags stay. A manager the chooser does not list gives
no `↳`.

- Tag agents and press **n** to start a new manager for them, in the first one's
  project. **Request** is its first task, and optional.
- With nothing tagged, **n** asks for the type, Agent or Manager. A manager needs
  tmux or Kitty; one started from the chooser in a plain terminal window cannot.
- A new manager also asks for its **Team model** and **Team effort**: what the agents
  it creates run on for the selected provider. Default leaves them to
  `[harnesses.PROVIDER] team`, shown in brackets.
- **E** on a manager changes them later, one provider at a time; Enter saves.
- Tag agents, select another, and press **m**: the selected agent manages them too;
  they keep their other managers.
- **M** takes the selected or tagged agents out of every team.
- **Space** on a manager folds its team, as the apps do; the chooser remembers it. A
  folded manager shows how many it hides (`▸3`) and the icon of an approval or
  question among them.

Managers are told who joined or left. A change stands even when its manager could
not be told; the footer says why.

### Keys

| Key | Action |
| --- | --- |
| ↑/↓, j/k | Move |
| ←/→, h/l | Fold/unfold, move to parent/child; from the projects into a project's agents, and back |
| PageUp/PageDown, Home, End/G | Move by a page, or to the first or last row |
| Tab / Shift+Tab | Next / previous project |
| Enter | Open the selection; restore an exited conversation; on a project, go into its agents |
| 0–9, aa, ab… | Select a row by its hint (Enter opens) |
| f | Explicit hint mode |
| ' | On a member in another project than its manager: from its own project to its manager, from beneath the manager back to its own project |
| Ctrl+k | Jump to any agent, live or exited, or project by a few letters of its name or project. With nothing typed, the ones you last went to from this chooser come first, the one you are in second, so Ctrl+k Enter goes back; then the rest, most recently active first. An agent opens as Enter opens its row; a project is selected in the tree |
| / | Search names, paths, commands, providers, states, ignoring case and accents as the apps do; in the projects view, the list you are in: the projects by name, or one project's agents. Enter keeps the filter and the selection where they are |
| Esc | Leave search; in a project's agents, back to the projects; otherwise clear search and filters and show every project, including those with no agent |
| c | Cycle view: all → agents → each provider |
| ! | Only agents that need you |
| Alt+Shift+↓ / Alt+Shift+↑ | Select the next / previous agent needing you, in any project: a question or approval first, then unread replies |
| e | Hide or show exited conversations in the tree and history; remembered |
| g | Switch focus between the projects or tree and history |
| n / N | New agent (a new chat from Chats, or with no project and folder), or a manager for the tagged agents / new ordinary session |
| s | Schedules: a new one for the selection, or the selected schedule |
| p / C | Personal tasks / their week calendar |
| U | People; `a` on a row: its actions, as the app's People and Sharing |
| Ctrl+g | [Chats](#chats): the chats as the apps show them; Ctrl+g again comes back, the open chat's agent selected |
| o | The selected agent's chat, in Chats |
| w, Alt+w | [Overview](overview.md#overview) |
| , | Settings |
| Alt+r / Alt+Shift+R | Mark the selected agent's chat / every chat as read |
| v | Toggle the preview |
| Shift+Enter, Alt+q | Type into the previewed terminal or write in the previewed chat / back to navigation (in the chat's message box they start a new line and queue; Esc leaves it) |
| Alt+v | The selected agent's chat or its terminal, in the preview |
| Alt+arrows, V | Scroll the preview / follow its cursor again |
| +, = / - / Space | Expand all / collapse all / toggle branch; Space on a manager folds or unfolds its team |
| O / r | Cycle sort / reverse |
| t / T / Ctrl+t | Select (tag) rows for X, S, n, m, or M / tag visible / clear tags |
| x / X | Close selected / tagged after a confirmation listing everything affected; on an exited row, delete it from history |
| S | Stop the selected or tagged agents; conversations stay restorable, and an agent with an open question or approval is left running. One that does not exit reads "stopping 0:07" in the history; 10 s after the Stop, S force stops that process |
| Ctrl+r | Restart the selected agent: its process stops and its conversation resumes on the installed build of its harness. It asks first; an agent mid-turn or with a question or approval open asks again before its turn stops. An agent on an older build reads "Claude 2.1.330 · update available" in the history and the preview, and the footer hints Ctrl+r |
| m | Make the selected agent the manager of the tagged agents |
| M | Take the selected or tagged agents out of their team; on a manager, dissolve its team |
| E | The selected manager's team model and effort, by provider |
| Y | Edit the selected project: its name, colour, and default place |
| A | On a project with a [`vendetta.toml`](project-file.md): trust it, approve what it added, or stop trusting it, after a confirmation listing the agents (provider, model, team) and schedules it runs; on a declared agent awaiting approval, approve it alone |
| d | Mute the selected or tagged agents, or unmute them when all are muted: only their own alerts and timers reach you |
| P | Keep the selected or tagged conversations, live or exited, from auto-delete, or stop keeping them when all are kept |
| R | Rename the selected agent (an exited row, or a tab or pane showing one agent) for every client, or a session, tab, or pane title, starting from its current name; an agent saved with an empty name gets its own title back |
| Ctrl+u | Clear the text being typed: search, rename, or a form field |
| b | Open the terminal's own chooser |
| Alt+Shift+A | Select the Master agent |
| ? | Help |
| q, Ctrl+c | Quit; Ctrl+c in a chat's message box with text clears it first |

Hints count from the selected row (`relative_jumps`) and, by default, only select;
press Enter to open (`confirm_jumps`). Hint letters skip command keys, so a hint
never triggers a command. The mouse wheel scrolls the list or preview, and a click
selects. All keys can be [remapped](configuration.md#custom-shortcuts), the chat's
under [`[tui.keys.chat]`](configuration.md#chat-shortcuts).

### Chats

Ctrl+g shows your agents' chats as the iPhone and web apps show them: the
Master first, then each project's chats, with the open chat beside the list.
Each row shows how long ago its chat last moved and its last words.
The first time, the chooser pairs with the app plugin as a device named
"Terminal on HOSTNAME"; on a worker linked to a coordinator it talks to the
coordinator's app. If the app plugin is off or the worker is restarting, Chats
says so and tries again every few seconds; Ctrl+r tries at once.

Tab opens the next chat that needs you: a question or an approval first, then
unread replies; Shift+Tab goes back. Backspace or Alt+← opens the chat you had open
before, so you can flip between two. After you press a key in the list, its order holds
for a moment, so a number opens the chat it showed. Type a number or Enter to open a chat, Enter again to write, Enter to send,
Ctrl+Enter to queue for after the turn; Q opens the chat's queue to edit, reorder,
remove, or clear what waits, resume a stopped queue, and queue again what a restart
dropped. In an open chat a number picks a question card's option; Other / custom
puts your answer in the message box under the question, and sending it gives the
card's next step the keys. `@` names another agent or an open task, as in the apps: the agent gets where to
find it. `@Photo 2` names the message's second attachment, a photo; removing one renumbers
the rest. In a shared chat, `@` also offers its people: naming one makes the message a note
that only they see, never the agent, with no attachments or reply. A draft stays with its chat, with its
reply and what it names, across restarts too, and its row says "Draft:". Up in an empty message box brings back
what you sent in that chat; Esc drops a reply you started, then leaves the box; Ctrl+c clears
the box, and Ctrl+c again with it empty quits; Ctrl+z undoes, Ctrl+u at a line's start joins it to the
line above, Alt+e gives a long message the chat's full height, and Alt+Shift+E opens it in
`$VISUAL` or `$EDITOR` (else `vi`), the chooser coming back once the editor quits. Agents in the switcher show their chat's unread replies beside their titles once Chats has connected. Ctrl+x interrupts a running turn or
stops an idle agent, F2 renames, Delete deletes, Ctrl+o opens the agent's
terminal pane (another worker's or a sandbox's agent: its screen, read-only, in the switcher), Alt+. lists the open chat's actions as the apps' menu does (pin, mute, keep, picture, managers, usage and context, team model and effort, restart, a plugin's items). Usage & context shows the agent's model, how full its context is, the session's tokens, and the plan's limits, read again every 10 seconds; `m` and `e` switch a running Claude or omp agent's model and effort, `r` reads it again, and `?` lists every key. Each plugin page beside the Overview has the same letter as in the web client's sidebar: `g` then that letter opens it, in Chats, the preview's chat, and on the Overview; `?` lists them. `n` starts a new agent in the
selected project. `vendetta tui --chats`, or `start = "chats"` under `[tui]`,
opens the chooser on Chats.

Shift+Enter, Alt+Enter, or Ctrl+J start a new line, in tmux with either
`extended-keys-format` too.

To attach files, paste their paths or `file://` URIs, press Ctrl+V for the
clipboard's image or copied files, or press Ctrl+F to type a path, with Tab
completing it. Each file shows as a chip above the message box with its name,
type, and size. ↑ picks a chip, and Del removes it; Backspace in an empty box
removes the last chip. Photos, videos, PDFs, archives, and any other files go
with the message, within the apps' limits: photos up to 8 MiB, other files up to
256 MiB, and at most 4 videos or large files a message. In the transcript,
attachments show by kind: 🖼 image, 🎞 video, 📄 file. Enter on the message opens
them in your system viewer. In Kitty, and in tmux inside Kitty with passthrough
on, photos show inline.

Your messages sit on the left, under You with their time and delivery status, on a raised block. The open chat uses the panel's whole width. `chat_width` under `[tui]` caps
it at that many columns, centered.

Reading a chat: ↑/↓ select a message, starting from those on screen; PgUp, PgDn,
and the mouse wheel scroll; End jumps to the newest, which the marker at the bottom
counts while you read further up. Each day the chat crosses is marked with its date,
and links open on a click in terminals that support OSC 8 hyperlinks. `.` on a
message lists what to do with it: copy its text, a code block, or a link, open a
link, read it in full, or reply. On your own message it also offers Send now
(stops the agent's turn so it goes next) or Cancel while it waits, and Send again or
Discard when it failed: Send again goes with its reply, what it named, and its files,
while this chooser still holds them. Shift+C copies it at once. Read in full shows the
message as sent, over the whole view, and leaves the mouse to the terminal, so you
can select from it. `f` finds words in the chat: `n` goes to an older match, `N` a
newer one, Esc closes it.

### Layout

`[tui.layout]` in the [configuration](configuration.md) places the panels and sizes
them. Columns run left to right, each stacking its panels top to bottom; rows run
top to bottom, each placing its panels side by side. Sizes are percents: a column's
width or a row's height of the chooser, and `"name N%"` of its column or row. Panels
without a size share the rest.

```toml
[tui.layout]
columns = [
  { width = 45, panels = ["projects 40%", "agents"] },
  { panels = ["history 40%", "preview"] },
]
```

The panels are `projects` and `agents` together, or `tree`, every project's agents
in one list; `history`; and `preview`. Leave one out to hide it. A hidden panel
(`[tui.history] enabled = false`, **v**, or a terminal too narrow for the preview) gives
its room to the others.

```toml
# The tree with history beneath it, the preview on the right
columns = [{ panels = ["tree", "history"] }, { width = 40, panels = ["preview"] }]
# The preview along the bottom
rows = [{ panels = ["tree", "history 35%"] }, { height = 45, panels = ["preview"] }]
```

A layout that makes no sense is replaced by the default, and the chooser's header
says why.

### Preview

The preview mirrors the selected pane live, with colors, at 30 fps by
default. In the projects view it shows only a live agent's terminal. An agent in its project's Agents window is shown alone at the preview's size,
while no terminal shows that window; other panes are shown at their own size. It
hides on narrow terminals.
**Shift+Enter** sends your keys, Ctrl+C, and pastes to that exact pane; press
Shift+Enter or **Alt+q** to return. Typing stops if the pane closes or restarts.

An agent in a sandbox, shared with you, or on another worker of your coordinator shows
the screen its worker reads, once a second, labelled read-only. An agent in no
terminal pane shows its chat, with a line saying why.

**Alt+v** shows the selected agent's chat in the preview instead: its transcript and
message box, as Chats draws them. Shift+Enter writes in it, Enter sends, and in it
Shift+Enter starts a new line and Alt+q queues, as in Chats. Esc leaves
the message box and then the chat, Alt+arrows scroll it, and a digit answers a
question's or approval's button while you are in it. Alt+v again shows the terminal.
Its title row names the agent, its state, and where it runs; its keys show dim under
the transcript. A team update is a card, one row per member, each quoted reply in full;
Enter on the selected update folds each to its first line.
`[tui.preview] show = "chat"` shows the chat first.

### Profiles

A profile is a set of `[tui]` settings for one way you open the chooser, such as a
popup you pick an agent from and a window that stays open on your chats.
`[tui.profiles.NAME]` holds any `[tui]` keys, tables merged key by key over `[tui]`;
`[tui] profile` names the one used by default, and `vendetta tui --profile NAME` picks
another.

```toml
[tui]
profile = "picker"

[tui.profiles.picker]

[tui.profiles.chats]
exit_on_jump = false
preview.show = "chat"
```

`exit_on_jump = false` keeps the chooser open: Enter shows the agent in your
terminal and the chooser stays where it is, **q** and Esc never close it, and Ctrl+C
does.

### Compact layout

Below 100 columns or 24 rows, for example on a phone or in a small popup, Vendetta
hides the preview and auxiliary chrome. It keeps titles, status icons, hints,
history, search, and help, and Shift+Enter still types into a terminal, on the whole
screen. It works down to 20×6. Whatever the layout, it shows one list with history
below: the tree, or in the projects view the projects, or after **→** the selected
project's agents. See `[tui.compact]` in [configuration](configuration.md).

## Without a terminal

[tmux and Kitty](terminals.md) are Vendetta's terminals: it reads, types into, and launches in
their panes. It still finds agents running in any other terminal, and lists them under
their git project (or Chats, outside every repository), in the tree and in the history,
next to that project's session if it has one.

- **Enter** raises the agent's terminal window on Hyprland.
- The preview shows its details instead of the screen.
- Messaging, `vendetta agent`, questions, images, prompts to and interrupting Claude Code, omp,
  and OpenCode, Claude's slash commands, and stopping work as in tmux.
- Prompts to Codex and Gemini, other providers' slash commands, and
  interrupting those agents type into the terminal, and `vendetta agent read` captures it, so
  they need tmux or Kitty.
- An agent inside a tmux server other than Vendetta's stays unlisted.

To start new agents in a terminal window, set the window command. The agent's
command is appended, and `{cwd}` becomes its directory:

```toml
[launch]
window = ["kitty", "--detach", "--directory", "{cwd}"]
```

When the chooser itself runs outside every terminal, **`n`** then opens a new window of that
terminal. `vendetta agent create --placement terminal` does the same.
Schedules, Telegram, Discord, and the Master start agents in the terminal `[launch] terminal`
names, tmux by default.

## Activity history

History sits top right, or wherever [the layout](#layout) puts it; press **g** to
focus it. It lists every live agent
in the HUD's order (running first, then most recent), then exited conversations,
newest first. The order stays fixed while the chooser is open, and new agents are
appended at the end.
A Claude whose Vendetta Mod stopped reporting reads unknown, and its row says for how
long ("status stale for 3h").

- **Enter on an exited conversation** restores that exact conversation in a fresh
  pane of its project's Agents tab. This works for Codex, omp, Claude Code, and
  OpenCode, and needs the provider in `PATH` and the original directory.
- **Enter on a project header** opens the project normally. If the session is
  gone, it is recreated with a shell in the recorded directory; nothing is resumed.
- **`x` on an exited row** removes it from history. It keeps the conversation files
  and deletes its Telegram topics, Discord channels, and app chats.
- **`!`** in history shows agents that asked for something: questions, approvals,
  completions, usage limits, and errors.

Exited conversations also appear as gray rows in the tree, at their recorded
project and tab.

```toml
[tui.history]
enabled = true
max_entries = 200   # 1–2000
events = ["started", "working", "input", "approval", "completed", "limited", "interrupted", "stopped", "error", "detected"]
```

Journals live in `~/.local/state/vendetta/history`, kept for seven days. They hold
states and target metadata, never prompts, messages, or tool arguments. Delete the
directory to clear history.

### Auto-delete

The worker can delete stopped conversations once they have been stopped a while,
as **x** does: the history entry, its Telegram topics, Discord channels, and app
chats. Conversation files stay. Exited rows it will delete say when ("deletes in
2d"); **P** keeps a conversation, live or exited, so it is never deleted.

```toml
[auto_delete]
enabled = false
after = "72h"          # 1m to 6d: 3d, 72h, 1d12h, 90m
projects = []          # regexes over project names; empty means every project
skip_projects = []     # regexes; a match is never auto-deleted, whatever projects says
ephemeral_after = "30m" # 1m to 6d; ephemeral conversations, even with enabled = false
```

A pattern matches anywhere in the name unless anchored: `"^coach$"` is that project
alone. Besides kept and skipped conversations, auto-delete leaves live agents, those a
schedule reuses or targets by session, the Master, a manager whose team has
members, and a member whose manager is running. `after` stays under the history's
seven days, which a pass needs to see a conversation; one that stays past them leaves
the history as before, its topics and chats untouched. `vendetta agent auto-delete --dry-run` lists what the next pass
would delete and why each other stopped conversation stays, even while auto-delete
is off. The worker rereads the setting and runs a pass soon after it changes, then
every ten minutes; `vendetta agent keep` and `unkeep` take conversation keys.

An ephemeral conversation goes once it has been idle for `ephemeral_after`, whether
auto-delete is on or not and whatever `projects` says: a live one is stopped first,
then deleted as above. Idle means no turn running, no question or approval open, and
no prompt sent or waiting for that long. The apps make a new chat ephemeral with the
timer button, or an existing one from its menu; `vendetta agent create --ephemeral`
and `vendetta agent ephemeral KEY` (`--off` to clear) do the same. Keeping a
conversation ends its being ephemeral, and making it ephemeral stops keeping it. The
Master, a manager whose team has members, a member while any of its managers runs, a declared
agent, and a schedule's conversation never go this way. The worker checks every
minute, so one goes within two minutes of its time.
