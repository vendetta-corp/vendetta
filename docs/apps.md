# iOS and web apps

<p align="center">
  <img src="images/ios-list.png" width="240" alt="iPhone chat list with Master, projects, and agent states">
  <img src="images/ios-chat.png" width="240" alt="iPhone chat with an agent's replies, its message box saying what it is at">
  <img src="images/ios-question.png" width="240" alt="iPhone question card with a recommended option">
</p>

![The web app: a running agent's chat between the list and its changes](images/web-chat.png)

The iPhone app and the web app show the Master and each project's agents as chats:
live state, replies as they are written (with Claude for now), questions and approvals as cards, voice notes,
photos, videos, audio files, documents, and pages, along with the
[overview](overview.md#in-the-apps), history, [schedules](scheduling.md),
[tasks](tasks.md), [changes](changes.md), managers, and models. Both talk to the
app plugin over one private WebSocket; pairing a device is in
[Connect](https://docs.vendetta.sh/start/connect/).

Elsewhere: [voice notes, Listen, voice mode, and calls](https://docs.vendetta.sh/using/voice-mode/),
[marks](https://docs.vendetta.sh/using/marks/), [Progress and usage](https://docs.vendetta.sh/using/progress/),
[keys and search](https://docs.vendetta.sh/using/search-keyboard/), and
[muting, unread, alerts, and Live Activities](notifications.md).

## Which computer the iPhone app is on

Paired with a [coordinator](coordinator.md), the iPhone app shows under the list's title what it is
connected to: the coordinator, or one of its computers. Tap it, or **Settings → Computer**, to choose
another, the coordinator first. One without an address (`public_url` in its `[plugins.app]`) can't be
chosen.

The app stays there, across relaunches too, and never moves by itself. When that one can't be reached, a
banner says so and offers the others; the app keeps showing what it had and keeps trying.

Chats, drafts and unsent files are kept for each computer, and show again when you go back to it.
Messages that have not arrived, uploads and shares wait for it too: when you go back they go on, never
twice.
Notifications and Live Activities come from the coordinator wherever the app is connected: the app
connects to it for a moment whenever iOS gives it a new token for them. While the coordinator can't be
reached they may stop; opening the app tries again, and **Settings** says whether the iPhone is
registered. Tapping a notification opens its chat where you are, if that computer lists it too; else the
app switches to the computer that sent it, and says so. Before a choice, a tap never switches.

## Chats

Each chat's row says:

- its state as an icon, its title (bold while it needs you or holds something unread), how many
  replies are unread, and how long it has waited or when it last did something;
- what it waits for: the question, the command awaiting approval, or when its limit resets; on a
  reply you have not read, its last words;
- where it runs, in words: its harness's logo, its host, its sandbox behind a box, its project and
  its branch. The host shows in full; what comes last is cut first. At that line's end come its
  team ("2 of 4 working"), its subagents or its manager, then its changes (`+14 −2`) or pull
  request (`#412`).

Tap the list's title, **Inbox**, to group it on this device and for History, Select agents and Mark
all as read (it asks first). **By state**, the list has Needs you, Review and Working, then Snoozed
and Settled, folded; muted chats are left out, except one waiting on an approval. **By project**,
Chats come first, then pinned projects, then the rest. The Master stays on top either way. Tap a
section's name to fold it; on the web it stays folded until you open a chat inside it.

**History → All chats** lists every chat with an agent on the computer you are connected to, or on
any of them when connected to the coordinator, of any age, also
one whose agent is gone or left with `/clear`; search it by title, project or computer. A chat opens
to read, and new messages come in while it is open; **Open chat** goes to the live one. What you
opened stays on this device until you unpair it. While a computer can't be reached, its chats say as
of when they are shown; one whose chats can't be read is named above the list. Far behind,
a chat opens at its newest messages and says so. A conversation that began and ended while its
computer couldn't be reached gets its row in the list once it is back, if it is of the last day; an
older one is here only.

Within a project: pinned agents, then those its `vendetta.toml` declares, then other live agents,
then exited ones; a new agent shows at the top of its group. Rows stay put as messages arrive and
states change: only pinning, reordering, and an agent starting, exiting, being created, or deleted
move one. A project's header shows how many live agents it has, those that need you by state, and what
its `vendetta.toml` needs; folded, also how many work. Click or tap it to open the project and its
rows, and again to fold them; its chevron folds and unfolds without opening. On the iPhone the heading
also has buttons for its tasks, its schedules, and a new agent (+), and a ··· menu for the rest. A project stays listed
once all its chats are gone; open it to see its history and start a new agent there. A manager's
team folds under it: on the iPhone tap the chevron at the end of the manager's row, after its team's
words ("1 needs you"), on the web the one under its state. A search opens folded teams. A member of
several managers shows beneath each.

Pin or unpin a project or a chat from its menu; a pin beside its name marks it, and pins are the same on every device and in the
chooser. **Edit pins**, in the web app's Ctrl+K, and **More → Pins** on the iPhone reorder pinned
projects. A dragged chat moves
only among its group's rows, a dragged manager among its peers with its team folded.

In the web app, a rail at the left holds every screen, the plugins' and the app's own, each with
its count and its key (in the tooltip, and as a chip while Alt is held); your plan's usage and
Settings are at its foot. With Settings → Projects follow the open chat on (the default), the open
chat's project lists all its agents and the other projects fold to their headers; at home every
project is folded, so Esc out of a chat leaves a short list of projects to move between. A project
folded or opened by hand stays so until you open a chat in another project or go home. With the
setting off, projects fold only by hand, each listing the per-project number of agents set in
Settings before See all. Ctrl+K is the one box for jumping and doing: empty, it lists what needs you,
recent chats, and a few actions; typing searches chats, projects, and messages; `>` lists only
actions, which include every screen. Ctrl+1 to 9 open the numbered chats. Alt+Down and
Alt+Up go through the chats in the order the list shows them.

On the iPhone and iPad, a tab bar holds Inbox (with how many agents need you), Tasks, Voice, and
More: every plugin screen (Overview, Changes, Issues, Resources, Apps, Usage, …) with its figure or
what it has new, then Calendar, Schedules, History, Pins, Command mode and Settings. **Settings →
Bottom bar** adds any of these to the bar, takes others off and, dragged, sets their order, on this
device. The bar holds up to five; More always stays and lists the rest. Voice, Pins and Command mode
act at once; the others open their screen, on the iPhone in a tab of its own. **Reset** brings the
first four back. The iPad's list is its Inbox, so there that button only comes and goes. Tap
**Tasks** for the list or the calendar. A project's screen has a line saying how its agents stand
("2 need you · 3 working"), its tasks and schedules as rows, its `vendetta.toml` (the row says when
it waits for you, and opens its details with Trust or Untrust), then its agents; **Pin project**, its
menu and **New agent** are at the top. Swiping a row left shows Delete, Stop,
and Pin, and **More** for the rest of the row's menu; a full swipe deletes.

**Row size** in Settings (Compact, Regular, or Large) sets how tall the list's rows are on
this device: agents, team members, and project headers. Chats keep their size.

### In a chat

- **Its title** opens the chat's menu, which begins with the whole title, its project and whom it
  works for. A **1** on the title's arrow is an update that waits for a restart. (On the terminal
  app, which has no Details sheet, **Move to another computer…** stays in this menu.)
- **Details**, first in that menu, shows what there is to know about the agent: its state and since
  when; its **Host**, sandbox, project, branch, changes and folder; its harness, and its model and
  effort, changed right there; its **Login**, where another serves it, which restarts it; how much of its context and of each plan limit is used, and when that
  resets; its subagents, managers and team, each a tap from its chat; and whether it is muted, kept,
  shared, or declared in a file. **Usage details**, **Restart** and **Stop agent** are at its foot.
- **Details → Host** moves a chat to another of your computers on the web and the iPhone. It lists
  your computers with the one it is on checked; any computer that cannot take it stands grey with
  the reason under its name (offline, needs an update, project unknown there). Where the chat cannot
  move at all (Master, sandbox, declared, shared, a harness that cannot, or a single computer), the
  host is plain text without an arrow. Picking another computer asks once (**Move to NAME?**) with
  what stays behind and **Move** (idle) or **Move when this turn ends** and **Move now** (in a
  turn). While it waits or moves, the Host row shows the new computer with **when this turn ends**
  (or **when background work ends**) or **Moving…**, with **Stay on NAME** in the dropdown, and the
  chat shows the same banner with any trouble below.
- **Reply · Normal · All** sets how much of the work shows, per device: a switch at the top on the
  web, in the title's menu on a phone. Reply shows your prompts, final replies, questions and
  approvals. Normal folds the work between two pieces of text into one line, "Worked 9m" with how
  much it read, edited, ran and thought and the lines it changed, which opens to the calls. All
  shows every call opened.
- **The message box** says on its top edge what the agent is at, whenever it isn't simply ready: the
  step or command in hand and for how long, when its limit resets, or that its host is unreachable; a
  question or approval stands in its card above. At that line's end are its subagents, the messages
  queued and its plan (`3/5`). Tap it for the plan, the queue, the subagents and the
  [background jobs](#background-jobs). A message still to be sent shows there
  with **Send now**, **Edit** and **Remove** (**Cancel** on one the harness holds) where its harness
  allows them. While its host, its sandbox or whoever shares it is out of reach, a chat is read-only
  and says so there. Under the text are the model and effort, the permission mode, and how much of the
  context is used ("Opus 5.6 · high · 42%"), amber from 80% and red from 95%; where it gets narrow the
  mode goes first, then the effort. Pressed, the figure opens the agent's details. It is there for Claude,
  Codex and omp agents, and after a compaction again within half a minute of the next answer. On a phone held sideways, while you type,
  they stand beside the text, or a note's warning in their place, and the line on its top edge, the pinned
  pages, and an open search make room for the messages. A search you type in has the box's place; **Search
  in chat** in the chat's menu brings it back.
- **Changes** lists the chat's changes first when it has several (title and +/−), then reads the
  change one hunk at a time: switch between This turn, uncommitted work and the branch, step with the
  arrows or a swipe, long-press a line to comment, and **Send N comments** sends every comment on the
  change as one message. On the web it is a tab of the panel beside the chat, with **Plan**,
  **Terminal**, **Team** and **Usage**.

A chat's menu, under its title, holds, among others:

- **Interrupt**: ends the current turn as Escape does; the agent keeps running and your
  queued messages go on.
- **Snooze…** (in 1 hour, tonight, tomorrow morning, or a time you pick) hides the chat in
  the list's folded Snoozed section until then, and a question, an approval, an error or a new
  reply brings it back sooner; **Unsnooze** brings it back now. **Settle** moves a chat you are
  done with to the folded Settled section; **Unsettle** returns it. The web palette offers the
  same for the chat in view.
- **Notify on team updates** / **Quiet team updates** (on a manager): whether its replies to
  its team's updates alert you, over the Manager updates setting in Settings
  ([manager updates](notifications.md#manager-updates)).
- **Mark as read**, **Mute**, **Keep**, **Make ephemeral**: see [unread](notifications.md#unread),
  [muted agents](notifications.md#muted-agents), and
  [keeping and deleting](agents.md#keeping-and-deleting).
- **Delete**: asks right there, then stops the agent if it is idle and deletes its chat,
  history, Telegram topics, and Discord channels; its files stay. Refused for the Master, a
  kept chat, a manager whose team has members, and an agent working or asking. While its
  computer is off, the chat says "Will be deleted when mini is back", with **Take back**; if
  that computer keeps it, the chat stays and says why.
- **Managers…**: add and remove its managers. **Remove from manager** beneath a manager
  leaves that team.
- **Restart agent**, **Usage & context**, **Team model & effort**, the chat's picture, and
  plugins' items such as **Changes**.

Agents link other chats, or one reply in one, as `vendetta://conversation/…`. Tapping
one opens that chat at the reply and highlights it, whether the agent that wrote it runs
in a sandbox, on this worker or on another. A chat's [web link](#links) does the same.

### Background jobs

What an agent left running, such as a build, a watcher or a dev server, shows as a count on the
message box's top edge, in a turn too. Press it for the list: what each job is and since when it
runs. The same list is in the agent's details, and on **B** in the terminal app. Press a job for its
whole command and its latest output, which stay fresh while you look; one that ends says so and
keeps what it showed. Where Vendetta can't tell whether it still runs, it says that instead. A subagent shows what it is doing.

Claude Code and Antigravity tell all of this, headless and in a terminal; an Antigravity timer says how
long it was set for and what it asks. Of other harnesses the list has the jobs they report, and says
when they don't tell more.

## Sending

Once Vendetta accepts a message to a Claude, Codex, omp, OpenCode, or headless Antigravity agent, its mark under the
bubble says what the agent did with it:

- **Queued**: the agent has not taken it yet, as while Claude holds it for its running
  turn. While a Claude, omp, or headless Antigravity agent works, **Send now** stops the turn and sends what waits
  as its next turn; if the turn took the message meanwhile, it goes on with it. A message sent while a question is open waits for the answer, and one sent while an approval is waits until the call it asks about is done. While
  it can still be kept from the agent, **Cancel** takes it back.
- **Read**: it started a turn or joined the running one.
- **Not delivered**: the agent will never read it, as when Escape in Claude's terminal
  dropped it, or the agent exited first. **Resend** sends the same text as a new message,
  whenever the chat takes a prompt. Nothing is resent for you.
- **Cancelled**: you took it back.

Photos, slash commands, and the message that starts an OpenCode conversation show only how they
arrived. OpenCode keeps what is queued when a turn is stopped or its terminal closes, so a message
to it never reads Not delivered. A mark the worker forgets in a restart goes away; it never turns into Read.

**Queue** (Ctrl+Enter on a keyboard) holds up to 50 messages for after the turn, each in a turn of its own;
reorder, edit, or remove them. The words stay in the message box until Vendetta has them. Queued messages wait on the agent's computer, over restarts too. Stopping the agent or a refused
message pauses the queue until you resume it. One marked Not confirmed may have reached the agent: Send again
queues it once more. A chat someone shares with you has no queue; one of yours that you share has one, which only you see. A prompt the agent got elsewhere, from the Master, its
terminal, or a schedule, shows in its chat too.

The device keeps a message until it has seen it arrive in the chat. Written while the server can't be reached,
it waits, says so, and goes by itself when the server answers, however long that takes: photos, files, and voice
notes too, each chat's in the order written. If the app ends, the server restarts, or an answer is lost, it goes
again and still runs only once. **Cancel** takes back one that waits; **Retry** is for one Vendetta refused. The app
has to be open for it to go. A message reads "Not confirmed" only when Vendetta can no longer say whether it
arrived, as after many days, a new pairing, or when its agent ended just as it got the message: check the chat, as Retry may then run it twice. Stop and Interrupt go
once more on reconnect. When a message's chat is no longer listed, the iPhone app says so over the list, where
you put the message in another chat or discard it.

The composer writes rich text: bold, italic, strikethrough, code, links, quotes, lists, and
code blocks, from the Format menu or the keyboard; it goes as Markdown. A draft keeps its
text and attachments on the device until sent, across a relaunch too, and so do the words for
an agent not started yet. On the iPhone, a draft whose chat is no longer listed shows over
the list, to put in another chat or discard. Tap an attached photo to draw on it, crop it, or
turn it. `@` names an attached photo (`@Photo 2`), another agent, or an open task: it starts
on the chat's project, and the bar by the list switches to another one, or to All. Chats at
work or waiting for you come first; those idle for three days and the ended ones stand behind
"older and ended". Type any words of a chat's title, project, computer, manager, or harness to
find it. Replying to a message, an in-between response included, sends its text as quoted
context. Typing `/` suggests the commands the chat runs: its agent's own (skills, plugins, and
MCP prompts included) and Vendetta's.

Videos and files over 20 MB upload first, up to 256 MB each, with progress, × to stop, and
**Send again** to go on. On iPhone, Vendetta is in the share sheet: share photos, videos,
files (up to ten), a link, or text to the Master, a recent chat, or a **New agent** in a
project. A share for a new agent joins the form you have open; what one message has no room
for opens a form of its own after it, and nothing shared goes until you start or cancel.

## Questions and approvals

A question shows as a card with its options, the recommended one marked; a question with
several parts walks through them and ends on **Submit**. For your own answer, choose
**Other / custom**: the message box replies to the card.

An answered question is one line, "You answered …", that opens to the answers. On the web the newest
question numbers its options: **1–9** answers, **Ctrl+Enter** answers the recommended one and goes to
the next chat that needs you.

A Claude Code, omp, or headless Antigravity agent's permission dialog shows as a card with the whole call: the
command or edit, the file, every other argument, and why it asks, with **Allow once** and
**Deny**. Allowed, the call runs once; denied, it is refused. Where a headless agent's dialog
offers **Always allow**, choosing it shows what it will allow from then on, whole, with any
warning its harness gives, before a second press confirms; where its **Deny** takes words, you can optionally tell the agent why.
A call too long to show whole says so, and allowing it asks first. Outside the chat **Allow** stands only beside a request
you can read whole; **Open** takes you to any other. A Claude subagent's card names the subagent,
and each open dialog has its own card. One that only the terminal can answer says so and has
no buttons. Other providers' approvals, and omp's while it has more than one open, wait in the
terminal. A card that can no longer be answered loses its buttons and says why: the agent
exited, the dialog closed or changed in the terminal, or Vendetta can no longer reach the
session.

When Claude Code finishes a plan, its card shows the whole plan, with **Approve** and **Reject**.
Approved, Claude goes on with it in the permission mode it had before planning. **Reject** asks what
should change; what you write, if anything, reaches Claude, which goes on planning. A plan that
changes gets a new card. **Interrupt** ends the turn with a plan or approval unanswered, so the agent
can then be stopped or deleted. Answer it in its chat or in the terminal; everywhere else it only opens its
chat. A plan over 48 KB, a subagent's, and one under a company's managed Claude settings or a Claude
Team or Enterprise login wait in the terminal.

Answers take no press for the first 0.6 seconds after they appear or move, so a press meant for one
request never answers the next. While a request waits in sight, what comes below it leaves it in
place, and the button down to the end shows there is more.

## New agent

**New agent** opens a message box: what you write is the agent's first message, with photos, files,
videos, or a voice note. Under it are the choices, each its own menu, in the order they matter:

- the project: Chats, or the project you came from. Projects others share with you are listed under
  your own, each with who shares it; a manager starts only in your own;
- the host it starts on, by its computer's name, with its sandbox if it runs in one
  ([places](projects.md#starting-an-agent)). With several computers it is **Auto**, each in turn, unless
  the project's settings name one. It always shows, as plain words when there is only one.
  **New GitHub run** makes a [runner](hosts.md#github-actions) first, by the name you type or the project's;
  the name of a run already going puts the agent on it;
- the harness, and its login where it has several ("Claude on desk", "Codex on the coordinator",
  "omp's own login");
- the model, of those the login has, and the effort. Both start on what the agent would run with anyway,
  by name, and that is what it starts on. On **Auto** it is what most of your computers start with;
  where none says, the first model the harness lists. A harness that lists no models, as OpenCode,
  has neither.

A harness or login the host's [placement rules](configuration.md#placement) refuse shows grayed, and
a line under the choices says why ("Codex can't start here: …"); picking another host moves off a
refused one. The same line says when a host is unreachable, or that the project is cloned there first.
A host, sandbox or shared project the form is on that goes away stays there, and **Start** waits until it is back
or you pick another. A project none of whose places takes the harness you picked shows grayed, with why.

**Start** starts it. A voice note sent where the start is refused stays, to be sent again or removed. **To Master** sends the text to the Master's chat instead. Its title's menu makes
it a manager: the message and its files are then its request, and its team gets a model and effort of its own. **Ephemeral**,
a switch on the web and the flame on iPhone, makes the chat [ephemeral](agents.md#ephemeral-chats). Choosing chats and then **New manager** opens
the manager's sheet with them as its team. **New agent in team** in a manager's chat menu opens it in the
manager's project: the agent, or a manager under it, starts in that team, muted, and shows beneath
the manager from the start. **Group**, in the same title's menu, makes one chat with several agents
([Group chats](groups.md)).

The new chat opens at once with your message waiting. Until the agent takes input, a bar
says where it is: starting, waiting for the agent, a prompt to answer in its terminal, or
taking longer than usual; if it fails, why, with **Retry**. What you write meanwhile is
queued.

A running Claude, omp, or Antigravity agent switches model or effort in its chat's **Details**: Claude,
and Antigravity without a terminal, wait for a running turn to end; the others take it only while idle. However it was switched (there, by `/model` or
`/effort` in the chat, or in the agent's own terminal), the message box shows it once it takes hold.

## Media

A video shows its first frame and length, plays in place, and opens in the viewer, which
pages through every photo and video in the chat (**Photos and videos** in the menu):
zoom, a filmstrip to scrub, frame steps, speeds from 0.25× to 2×, Picture in Picture,
Share, and Save. A video or audio file played once is kept on the device (1 GiB, least
recently used dropped first). A copy Vendetta removed reads "No longer kept".

## Subagents

While a Claude, omp, or Codex agent runs subagents, its row, the message box and the window under
its title say how many. The last two list each one's task, type, model, current call, and how long it
has run.

## Pages and pins

Pages an agent links (the `vendetta-pages` skill) open inside the chat. A page can send
the agent a message, which the chat shows with the page's title, and keeps its state in
`<page>.state.json` beside it, on the machine or in the sandbox where its agent runs. Pin a
page you reuse: a chat keeps up to ten pinned pages above its messages, and a page the
agent rewrites stays pinned. Ready-made pages are [apps](marketplace.md).

Agents link a page by the web link `vendetta page link FILE` prints. In a terminal it
opens the page in the web app, once [`web_address`](#web-app) is set; in the apps, in the chat. With a coordinator that
runs an app, the link names it, whichever worker made the page. `vendetta page check FILE`
reports what would keep a page from working: a file outside the pages folder or over
1 MiB, network loads, browser storage, or a missing viewport, title, or dark colours.

## Notifications

The bell at the top of the chat list (on the iPhone and in the web sidebar) opens **Notices**,
with a mark while anything there is unread or waits for a decision. Open confirmation cards
(such as changed config secrets or settings) stand on top with their buttons; below them are
alerts from your computers and programs, newest first. Each names its computer or program, and
tapping opens what it is about (low disk opens Resources, a project alert opens that project,
a program's alert expands its full text and time). There is no message box: writing to the
Master is done in the Master's chat.

The iPhone app gets pushes once `[plugins.app.apns]` is set up
([The iPhone app](https://docs.vendetta.sh/running/iphone-app/)). A browser notifies with
**Notifications** on in Settings: by push, with no tab open, or, where its push service refuses
(Brave's does until **Use Google services for push messaging** is on) or it has none, while a
Vendetta tab is open. On an iPhone the web app must be on the Home Screen first. Tapping a push for a notice opens Notices at that notice. Reading a chat, or answering its question, removes its notifications. While an
app is open, a message for another chat shows as a banner for 5 seconds. On iPhone, tapping one,
or a link to a chat, closes any sheet or picture over the chats; a form in it keeps what you typed for when you
open it again. What alerts and
what stays quiet: [Notifications](notifications.md).

## Web app

The web app is a program of its own, `vendetta-web`. One computer runs it, and it works with all of
them. It holds no login and no state, and needs no worker beside it:

```sh
vendetta plugin install web    # from source, this needs the web app's build tools
vendetta web setup             # runs it from login on, at 127.0.0.1:8742
```

On that computer, open `http://127.0.0.1:8742` and pair it with the link `vendetta app pair` prints. With
one computer that is all, and no setting is needed.

To open it from your other devices, publish that port over TLS with `[plugins.tailscale] web =
"vendetta-web"` in that host's config ([Tailscale](plugins.md#tailscale)), or with your own proxy.
Then name the address in `web_address`, on that computer, or in `coordinator.toml` for the coordinator's
app and every worker's:

```toml
# coordinator.toml
[plugins.app]
web_address = "https://vendetta.example.ts.net"

[[shared]]
settings.plugins.app.web_address = "https://vendetta.example.ts.net"
```

`vendetta people update` gives it to each person too. Open the address, and pair each browser with your
coordinator or a computer.

A computer takes the web app from `web_address` and from its own `http://127.0.0.1:8742`, and
refuses any other website. In a browser, a computer's own address (`https://HOST:8743/`) leads to the
web app at `web_address`, or says how to run one.

- The browser's **Install**, or **Add to Home Screen**, makes it an app. On an iPhone, pair inside
  that app: it shares nothing with Safari.
- The browser keeps a copy of it, so it opens while that host is off. Files for voice are kept once used.
- Over the chats it says which server it is on; tap that to choose another, the coordinator first. A
  coordinator's computers take its pairing. **Pair another** adds one of its own.
- Each browser is its own paired device. It keeps the most recently used 256 MiB of downloaded files, and
  played videos and audio up to 1 GiB, and asks the browser not to evict them.
- Each server keeps its own chats, drafts, voice notes, and unsent files there. A message that waits or is still on its
  way, an upload, or a failed message with its **Send again** stays there, and goes on when you choose that
  server again. A day after it first went, or once you paired with that server anew, a message on its
  way waits for **Send again** too.
- It never moves by itself: when a server can't be reached it says so and offers the others.
- Pushes come from one server at a time: from your coordinator, whichever of its computers
  the page is on. A click may open a chat on another server than yours; it says so, and only in that tab.
- Once paired, the page reaches only the servers it is paired with, their computers, and one more while
  you pair with it.
- After an update it restarts by itself, and the next load is the new version.

### Links

With `web_address` set, every web link opens there and says which server it is about: those agents and
Vendetta write to pages, chats, and changes, those Telegram and Discord get, and those that pair a
browser, other people's included. Without it, a link opens in the iPhone app and in the web app's chats;
a browser shows how to run the web app instead, so the terminal app opens a page's file, and
`vendetta page link` prints that address too. With it, a link made before goes on to the web app too.

```
https://vendetta.example.ts.net/#/at/HOST:8743/view/PAGE
```

- What follows `#` stays in the browser, so no web server's log holds a pairing code. The page takes the
  code out of the address as it opens.
- A link about another server you are paired with opens in that tab alone; the next one opens on the
  server you chose.
- When the browser isn't paired with that server, the page says so and offers to pair. It pairs only when
  you press **Pair**.
- A server is known by the address it was paired at, and a coordinator's computer by the one it has now.
  Paired under another name or port, it reads as not paired.
- The iPhone app opens these page links, and pairs with these pairing links, from the version that came
  with them on: update it before you set `web_address`.

### Home

With no chat open it shows **Home**: a line for what waits on you (project files to trust,
schedules paused for your check), a card for each question and approval to answer in place, the replies you
have not read, then what runs next, what is due today, and your plan's usage; with nothing waiting
it says "All caught up".

On a touch screen it takes the iPhone app's gestures for rows: swipe a chat right for Read, or
left for Delete, Stop, Pin, and Voice note; a history row left for Resume, Delete, and Keep; a
task right for Done or left to snooze it. Keys:
[Search and keyboard](https://docs.vendetta.sh/using/search-keyboard/).

## Connecting

Every connection needs a paired device: pairing, listing, and revoking devices are in
[Connect](https://docs.vendetta.sh/start/connect/), publishing the port in
[Publish](https://docs.vendetta.sh/running/publish/). Messages stay in the plugin's
memory; the photos, videos, and audio files chats show, your voice recordings among them,
are kept as private copies on disk, and files handed to agents in a private cache for a
day. Each device keeps its own history.
