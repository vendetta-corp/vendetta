# Overview

![The overview in the terminal: project frames with live agent terminals, launch lines, a minimap, and a side panel](images/overview.png)

The overview shows every agent's terminal at once. Press **w** in the chooser,
or **Alt+w** in tmux to open it in a popup. It opens with every window in view.

Each live agent is a window on a board, inside its project's frame, and each
project has a color of its own. The board is a tree: the Master's project on
top, and each other project under it, or under the project whose agent
launched it. In a frame, an agent sits above the agents it launched, and a line
runs from each agent to each agent it launched. A dot in a frame's header says
what its agents need most, in the board's own colors: red a question, an approval,
or a next prompt; yellow running; green ready; gray unknown. A window shows its tmux pane's live terminal; an agent
outside tmux shows its newest prompts and replies. The minimap in the corner
outlines the part in view. Moved windows and frames keep their place relative
to the tree as agents come and go. The selected window has a thick border and
its title on a solid blue bar, green while you type into it; zoomed far out, its
tile is solid blue.

A note with a clock above agents names the schedule that started them, with a
line to each; Enter or a click on it opens that schedule. An ended agent that
started a live one stays on the board, dimmed and marked ended, so every chain
is whole; **e** shows every recently ended agent too, and is remembered. Enter
on an ended agent selects it in the history, where Enter restores it.

| Key | Action |
|---|---|
| ↑/↓/←/→, hjkl | Select the nearest window that way; with nothing below, down goes right, and with nothing above, up goes left |
| Tab / Shift+Tab | Next / previous frame |
| Shift+arrows, HJKL | Pan |
| 0–9, letters | Type the hint on a window to select it; the view stays, and Enter opens it |
| + / - | Zoom in onto the selected window / out: below 100% a window shows its newest messages, or its terminal's newest lines, then only its title |
| z | Fit every window; again, the selected one at 100% |
| PageUp / PageDown | Pan by a page |
| Enter | Open the agent's pane; an ended agent's history entry, to restore it; a note's schedule |
| i | Message the agent, with the same guards as the apps |
| Shift+Enter | Type into its terminal, as in the preview, until pressed again |
| S / x / s | Stop it / close its terminal (an agent outside tmux has none) / schedule it, confirmed as in the tree |
| R | Rename the agent; every app shows the name |
| d | Mute or unmute the agent ([muted agents](notifications.md) show `nf-fa-bell_slash`, fallback ⊘) |
| a, Menu, Shift+F10 | The window's actions menu, each item with its key if it has one: Interrupt (only while it runs), Open, Message, Type, Rename, Schedule, Project color, Mute or unmute, Stop, Close |
| c | Choose the window's project color: arrows move between the 12, the frame showing each, Enter applies, Esc puts it back |
| m / M | Move the window / its whole frame: arrows move it, Shift+arrows further, Enter drops it, Esc puts it back |
| T | Put every window back in the tree, after a confirmation |
| u / U | Undo / redo your moves and tidies |
| o / g | Show or hide the side panel / move between it and the board |
| e | Show every recently ended agent, or only those that started live ones |
| ? | The overview's keys |
| Esc, q, w | Back, or close the popup |

With the mouse, click to select or to open a note's schedule, right-click a
window for its actions menu or a frame's header for its color, click a color to
apply it, drag a window's or note's title or a frame's header to move it, drag
the board to pan, and use the wheel to pan (with Ctrl, to zoom).
Clicking the minimap looks there. The worker keeps the layout for every client.

From 160 columns a side panel lists what needs you, the next scheduled runs and
schedules that failed, are uncertain, or need recovery, today's personal tasks,
and conversations that ended in the last day. Enter opens an entry: a schedule,
a task, or an ended conversation in the history, where Enter restores it; **x**
deletes an ended conversation. A compact terminal shows that list alone, with
running and ready agents too.

## In the apps

![The web client's overview dashboard](images/web-dashboard.png)

<p align="center"><img src="images/ios-dashboard.png" width="280" alt="The overview dashboard on an iPhone"></p>

The web client with no chat open, and the iPhone and iPad apps' Overview, show
your agents as a dashboard of four lanes: Needs you (a question or an approval,
the longest waiting first), Working, Ready, and Ended today. An agent moves to
its lane by itself as its state changes. Each card shows the agent's title, its
question, approval, tool call, or last reply, its project's colour, its
provider, how far it is through its todo list, its team (Manages N, or its
manager), the schedule that started it, and how long ago it last changed.

Answer a question or approve and deny right on its card; a question with more
steps or a note opens its chat. Click or tap a card to open its chat; hover (or
hold, on iPhone) for its other actions. Narrow the lanes by project, provider,
or search. The strip along the bottom shows the next scheduled runs, today's
tasks, and usage.

On the web, ←/→ move between lanes and ↑/↓ between cards, Enter opens the
chat, `/` searches, 1–3 pick an option of a question in focus, and a/d approve or
deny. On an iPhone the lanes are pages: swipe between them, or tap their
names; Coming up, at the end of Needs you, lists the next runs and today's tasks.

The Overview comes from the `dashboard` plugin (`[plugins.dashboard]`, in the example
config). With it off, the web client opens on the chat list and shows no Overview.
