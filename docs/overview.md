# Overview

The overview shows your agents in four lanes: **Needs you**, **Working**, **Ready**, and
**Ended today**, ordered with the newest reply or finished turn first. An agent moves to
its lane by itself as its state changes. It is the `dashboard` plugin's page
(`[plugins.dashboard]`, in the example config), which the chooser, the web client, and
the iPhone app each draw (with a **Projects** subpage to manage projects, pin them, and
launch agents). With the plugin off, the web client opens on the chat list and
the chooser's overview says to turn it on.

Each card shows the agent's title; its question, approval, tool call, or last reply
(expandable inline in the apps, with inline reply); its harness and where it runs; its team
or its manager; how far it is through its Progress; the schedule that started it; and how
long ago it last changed.
The header counts what needs you and what works, and holds the search; the filters hide
muted agents by default (**Hide muted** / **Show muted**) and narrow the lanes by project,
harness, or team. In the apps, a chat you snoozed or settled leaves its lane and the counts, and a
line under the lanes says how many are put away and shows them. A snoozed one is back when its
time comes. A manager you put away leaves too while its team still works. The chooser's Overview
keeps them all. Notices list what waits for you: **Restart the
worker** when an install replaced the binary the worker runs, schedules that failed, and
project files that wait on you. The strip along the bottom opens **Projects**, the next
scheduled runs, today's tasks, and usage.

A question with one pick and no more steps, or an approval, takes its answer on its card;
anything else opens the agent. An agent's request for a [secret](secrets.md#approving)
shows on its card with the item, the agent's reason and command, and its answers.

## In the terminal

Press **w** in the chooser, or **Alt+w** in tmux for a popup. Below 100 columns, one lane
shows at a time under tabs with their counts. Other plugins' pages sit beside it as tabs,
then, while any wait, **N secret requests**: every open request, its agent
shown on the overview or not, and what waits in your workers' own settings
([shared launch arguments](coordinator.md#shared-launch-arguments)). A page without lanes, such as [Changes](changes.md), scrolls as one
column.

| Key | Action |
| --- | --- |
| ↑/↓, j/k | The previous or next card in its lane |
| ←/→, h/l | The same place in the next lane that has cards |
| Home / End, PageUp / PageDown | The lane's first or last card / five cards on |
| Enter | Open the agent's pane; restore an ended agent; open a notice's schedule or project |
| 1–9 | Answer the selected card's question by its option; on an approval, 1 approves (one its card cuts is shown whole first) and 2 denies |
| / | Search; Enter keeps it, Esc clears it |
| f | The filters: Enter or Space picks, Ctrl+u clears all |
| t | Hide muted or Show muted |
| Space | Open or close the selected manager's team beneath its card |
| i | Message the agent |
| Ctrl+x | Interrupt its running turn |
| S / x / s | Stop it / close its terminal / schedule it |
| R / d / c | Rename it / mute or unmute it / choose its project colour |
| a, Menu, Shift+F10 | The card's actions menu; right-click opens it too |
| o | The chat the selected row names, in Chats |
| Tab / Shift+Tab, g then a letter | The next / previous plugin page; the page with that letter |
| ? | The keys |
| Esc, q, w | Clear the search, back to the page this one opened from, or close |

On a secret request, the numbers are: 1 this session, 2 deny, 3 once, 4 the project for
8 h, 5 always (it asks first). A card that just changed takes no number for a second.
On a page of diffs, `]` and `[` move between files and `m`/`M` mark lines
([Changes](changes.md#in-the-chooser)). With the mouse, click to select, click a selected
card to open it.

## In the apps

![The overview in the web client](images/web-dashboard.png)

<p align="center"><img src="images/ios-dashboard.png" width="280" alt="The overview dashboard on an iPhone"></p>

The iPhone and iPad apps' **Overview**, in More, shows the lanes; the web client's
Home with no chat open is described in [apps](apps.md#web-client), and the lanes stay at
**Overview** in its Ctrl+K actions. Answer a question or an approval on its card; one with more
steps opens its chat. Click or tap a card to open its chat; hover, or hold on the iPhone,
for its other actions. On an iPhone the lanes are pages: swipe between them, or tap their
names; **Coming up**, at the end of Needs you, lists the next runs and today's tasks. Web
keys: [Search and keyboard](https://docs.vendetta.sh/using/search-keyboard/#on-the-overview).
