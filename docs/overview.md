# Overview

The overview shows your agents as a dashboard of four lanes: Needs you (a
question or an approval, the longest waiting first), Working, Ready, and Ended
today. Press **w** in the chooser, or **Alt+w** in tmux to open it in a popup.
It is the `dashboard` plugin's page, which the chooser, the web client, and the
iPhone app each draw with their own pieces.

Each card shows the agent's title, what it asks, does, or last said, its
project's colour, its provider, its team, the schedule that started it, and how
long ago it last changed. The header says how many need you and work, and holds
the search; under it, the filters narrow the lanes by project, provider, or
team, and notices list schedules that failed and project files that wait on
you. Along the bottom, the strip shows the next scheduled runs and today's
tasks. Below 100 columns, one lane shows at a time under tabs with their counts.

Other plugins' pages sit beside the overview as tabs along the top, then Settings: a
row per page of settings a plugin offers, such as Secrets, its count what waits for you
there. On a settings page Enter flips the selected switch or runs the row's action
(Revoke, Remove); one that asks first, such as YOLO, takes its answer by number. A page
opens on its first card, else its first notice. A page without lanes, such as
[Changes](changes.md), scrolls as one column: the arrows move through its rows and,
in a diff, line by line. Esc goes back through the pages opened from others.

| Key | Action |
|---|---|
| ↑/↓, j/k | The previous or next card in its lane, or what lies above or below |
| ←/→, h/l | The card at the same place in the next lane that has cards; narrow, the next lane |
| Home / End, PageUp / PageDown | The lane's first or last card / five cards on; on a page without lanes, its top or bottom / a screenful |
| Enter | Open the agent's pane; an ended agent's history entry, to restore it; a notice's schedule or project, a button, or a strip part; fold or open a diff's file or a folded section; an app in use or a preview opens in the browser by its web link (a terminal cannot draw it), the line saying so |
| 1–9 | Answer the selected card's question by its option, or its approval: 1 approves, 2 denies; a request for a secret the same way: 1 this session, 2 denies, 3 once, 4 the project for 8 h, 5 always (asks first). A card that just changed takes no number for a second |
| / | Search the page; Enter keeps the search, Esc clears it |
| f | The filters: Enter or Space picks an option, Ctrl+u clears them all |
| t | Switch between All agents and Top level: agents with no manager, and those needing you |
| Space | Open or close the selected manager's team, a tree beneath its card in Top level; the arrows reach its cards. Open trees are kept. On a folded section, such as an app's notes, open or close it |
| o | Open the chat the selected row names, such as an app in use's agent, in its pane |
| i | Message the agent, with the same guards as the apps |
| Ctrl+x | Interrupt the agent's running turn, as in Chats |
| S / x / s | Stop it / close its terminal (an agent outside tmux has none) / schedule it, confirmed as in the tree |
| R | Rename the agent; every app shows the name |
| d | Mute or unmute the agent ([muted agents](notifications.md) show `nf-fa-bell_slash`, fallback ⊘) |
| a, Menu, Shift+F10 | The card's actions menu, each item with its key if it has one: Interrupt (only while it runs), Open, Message, Rename, Schedule, Project color, Mute or unmute, Stop, Close, then the plugins' chat menu items, such as Changes, then the page's own, such as Show team |
| ←/→ on a diff's file, ] / [ | Fold it / open it; the next / previous file |
| m, M | Mark the selected diff line or file for its agent (on a line, move to take more, then m again for the note) / send the marks with a message ([Changes](changes.md)) |
| c | Choose the card's project colour: arrows move between the 12, Enter applies it everywhere, Esc keeps the old one |
| Tab / Shift+Tab | The next / previous plugin page |
| g, then a letter | The plugin page with that letter, the same as in Chats; `?` lists them |
| ? | The overview's keys |
| Esc, q, w | Clear the search, then back to the page this one opened from, or close the popup |

A question with one pick and no more steps, or an approval, shows its answers on
its card when selected; anything else opens in its pane.

An agent asking for a password manager's item (`vendetta secret exec`) shows it
on its card: the item, field, vault, and provider, and selected, the agent's
reason and command and the answers: This session, Deny, Once, Project (8 h), and
Always, which asks first. A save names its vault; Other vault… picks another. The agent's other
requests follow once this one is answered. While any request is open, a tab
after the others says how many; it lists every asking agent's request, also one
the overview shows no card for, answered the same way. Settings lists it too. With the mouse, click to
select, click a selected card to open it, and right-click a card for its actions.

## In the apps

![The web client's overview dashboard](images/web-dashboard.png)

<p align="center"><img src="images/ios-dashboard.png" width="280" alt="The overview dashboard on an iPhone"></p>

The web client with no chat open, and the iPhone and iPad apps' Overview, show
your agents as a dashboard of four lanes: Needs you (a question or an approval,
the longest waiting first), Working, Ready, and Ended today. An agent moves to
its lane by itself as its state changes. Each card shows the agent's title, its
question, approval, tool call, or last reply, its project's colour, its
provider, how far it is through its Progress, its team (Manages N, or its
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
config). With it off, the web client opens on the chat list, and the chooser's overview
says to turn it on.
