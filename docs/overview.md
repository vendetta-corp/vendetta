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

![The web client's overview board](images/web-board.png)

<p align="center"><img src="images/ios-board.png" width="280" alt="The overview board on an iPhone"></p>

The web client shows the same board with no chat open, sharing its layout,
once its windows are laid out at their chats' heights: each window shows its
chat or its live terminal; hold or right-click anywhere on one with a chat for its
menu, Open chat and Voice note first, then its chat's actions. Select one to send it
a message, and double-click it to open its chat. Drag windows
and frames, pan by dragging the board or inside a window (a finger's flick
glides on; two fingers pinch to zoom), zoom, fit, tidy (once you confirm), and undo there too. The side
panel holds the same lists; on a phone-width screen a Lists button in the board's
corner, counting what needs you, opens them in a sheet over it. The iPhone app shows the
board from a grid button. Each window shows your last message, the agent's
latest reply, and what it is doing, or its terminal. One finger pans from
anywhere, and a fling glides on; two fingers zoom, a double tap zooms in, and a
two-finger tap zooms out. A window's title bar or a frame's header drags. A tap
brings a window close enough to read, as wide as the screen; holding it anywhere, or tapping its ⋯, opens its menu
with Open Chat and Send Voice Note first, and holding a frame's label its project
color. The board appears once its windows are laid out at their chats' heights. Its toolbar undoes,
tidies, fits, zooms, and switches between chats and terminals, and the minimap
moves the view. The lists open from their own button, beside
the board where there is room; an ended conversation resumes there after a
confirmation. On both, when a chat grows or an agent comes or goes and the
board is laid out anew, the window you're looking at stays where it is.
