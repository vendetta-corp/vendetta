# Overview

The overview shows your agents in four lanes: **Needs you** (a question or an approval,
the longest waiting first), **Working**, **Ready**, and **Ended today**. An agent moves to
its lane by itself as its state changes. It is the `dashboard` plugin's page
(`[plugins.dashboard]`, in the example config), which the chooser, the web client, and
the iPhone app each draw. With the plugin off, the web client opens on the chat list and
the chooser's overview says to turn it on.

Each card shows the agent's title; its question, approval, tool call, or last reply; its
project's colour, provider, and team (**Manages N**, or its manager); how far it is
through its Progress; the schedule that started it; and how long ago it last changed.
The header counts what needs you and what works, and holds the search; the filters narrow
the lanes by project, provider, or team. Notices list what waits for you: **Restart the
worker** when an install replaced the binary the worker runs, schedules that failed, and
project files that wait on you. The strip along the bottom shows the next scheduled runs,
today's tasks, and usage.

A question with one pick and no more steps, or an approval, takes its answer on its card;
anything else opens the agent. An agent's request for a [secret](secrets.md#approving)
shows on its card with the item, the agent's reason and command, and its answers.

## In the terminal

Press **w** in the chooser, or **Alt+w** in tmux for a popup. Below 100 columns, one lane
shows at a time under tabs with their counts. Other plugins' pages sit beside it as tabs,
then Settings: a row per page of settings a plugin offers, such as Secrets, its count what
waits for you there. A page without lanes, such as [Changes](changes.md), scrolls as one
column.

| Key | Action |
| --- | --- |
| ↑/↓, j/k | The previous or next card in its lane |
| ←/→, h/l | The same place in the next lane that has cards |
| Home / End, PageUp / PageDown | The lane's first or last card / five cards on |
| Enter | Open the agent's pane; restore an ended agent; open a notice's schedule or project |
| 1–9 | Answer the selected card's question by its option; on an approval, 1 approves and 2 denies |
| / | Search; Enter keeps it, Esc clears it |
| f | The filters: Enter or Space picks, Ctrl+u clears all |
| t | All agents, or Top level: agents with no manager, and those needing you |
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

The web client with no chat open, and the iPhone and iPad apps' **Overview** (Advanced
mode), show the same lanes. Answer a question or an approval on its card; one with more
steps opens its chat. Click or tap a card to open its chat; hover, or hold on the iPhone,
for its other actions. On an iPhone the lanes are pages: swipe between them, or tap their
names; **Coming up**, at the end of Needs you, lists the next runs and today's tasks. Web
keys: [Search and keyboard](https://docs.vendetta.sh/using/search-keyboard/#on-the-overview).
