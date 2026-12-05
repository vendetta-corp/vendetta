# iOS and web apps

<p align="center">
  <img src="images/ios-list.png" width="240" alt="iPhone chat list with Master, projects, and agent states">
  <img src="images/ios-chat.png" width="240" alt="iPhone chat with an agent's responses and its working bar">
  <img src="images/ios-question.png" width="240" alt="iPhone question card with a recommended option">
</p>

![The web client: a transcript of a running agent with its working line and the chat list](images/web-chat.png)

![A question card in the web client, with a recommended option](images/web-question.png)

The iOS app and the web client show Master and each project's agents as chats:
live state, replies as they stream, questions as native cards, voice notes,
read-aloud replies, [voice calls](voice.md#voice-calls), photos, videos, audio files, and pages, a message queue for after the agent's
turn, tasks, [schedules](scheduling.md) (a new agent each run, the same agent each
time, or one exact conversation; on a time, once, or on demand, for Run now and
[webhooks](webhooks.md)), the [overview dashboard](overview.md#in-the-apps), and search. Both talk to the app plugin over one
private WebSocket, the same one for every client.

A project stays listed once all its chats are gone, deleted by hand or by
[auto-delete](chooser.md#auto-delete): open it to see its history and start a New Agent there.
The agent starts in the project's folder even with no terminal session open; when Vendetta has
never seen that folder, New Agent asks you to pick a project.

Listen and voice mode read replies through `[plugins.speech.narration]` (on a
person's Vendetta, the admin's, [through the admin](voice.md#for-people)), or the device's
own voice without it.

In voice mode on the iPhone, start talking; under a second after your last word the note
is sent, with a tick and a sound. The iPhone's on-device speech recognition tells your
words from background noise (it asks for Speech Recognition the first time), so noise
alone sends nothing, and the note leaves out the quiet before you spoke. Each reply to it
is read aloud, then it listens again. A note Vendetta refuses, such as one whose
transcription failed, is said so. Send Now sends at once; a turn sends by itself after
90 seconds. Without speech recognition, it listens for your voice above the room's
level instead, which takes longer to notice you stopped.

The web client's voice mode takes turns the same way, with a small speech detector (Silero
VAD) that runs in the page: nothing you say leaves the browser until the note is sent. The
first voice mode in a browser downloads it with the client, about 6 MB, once. A browser
that cannot run it or record compressed audio listens for your level instead.

With [voice calls](voice.md#voice-calls) set up, voice mode on the admin's devices is a
real-time call instead: you talk the agent's work over, and the call sends it work only
when you say so.

In command mode you talk with the Master aloud, and it tells you what your agents need:
their questions, approvals, and errors within seconds, finished turns about a minute later,
grouped. Meanwhile that device makes no sound and gets no notifications for other chats.
See [Master: command mode](master.md#command-mode).

The headset (**Command**) in the top row of the web client's sidebar, also on a phone's
chat list (K), opens an open line to the Master: you talk, it answers aloud, and between your
turns it tells you what your agents did, from the [command feed](master.md#command-mode),
after a short tone, never over you. Command mode takes the whole screen, like a call: the
Master's latest reply large, its earlier replies and what you said smaller above. Each
agent a reply names on a line of its own is a live row (state, project, what it does
now), and the reply is read without those lines. Click a row to open that agent's chat
beside it (a sheet on a phone), with its own message box; the Master is told which
agent you are looking at. The Master's own chat stays as it is: **Master's chat** ends
command mode and opens it. The line at the bottom shows Listening, Thinking (for how long), Speaking (the
words being read), or Muted (how many replies wait). M mutes: nothing is heard or sent,
and what arrives is read when you unmute. R reads the last reply again. Escape closes the
agent's chat, then ends command mode, as End does, back where you were.

Every open question and approval the feed covers (agents with no manager, managers, and
every agent's approvals) shows as a card pinned at the top of the command screen until answered:
the agent, what it asks or the tool and command, and Open, which opens its chat beside
the Master. A new one plays a tone and is read at once, after you finish speaking; it
cuts in on a reply being read, which is read again after it. An approval card has its
dialog's Allow once and Deny (A and D while only one waits). Say "allow" or "deny" and
the browser reads it back ("Allowing Bash: git push… for Release notes"), then sends
your answer 3 seconds after the read-back, unless you say "cancel" or press Cancel on
the card. It answers the approval of the agent open beside the Master, else the only one
waiting; with several, say the agent's name ("allow release notes"), or it tells you which
wait and answers none. The Master never answers approvals.

Said on their own, these words are handled in the browser and never sent: mute,
unmute, repeat, stop (ends the reading, or the Master's turn while it thinks), end,
cancel, allow, deny. Everything else, "what's new" included, goes to the Master. The
browser recognises them on the device with its own speech recognition (Chrome's
on-device recognition); without it, Vendetta transcribes anything up to 6 seconds long
first, and what is not a word goes to the Master as that text.
The line listens while the Master thinks, with a quiet tick every few seconds until it
speaks. Talking over the Master stops it and takes your turn, using the page's echo
cancellation; `vendetta.voiceBargeIn` set to `false` in the browser's storage turns that off.

On the iPhone, the headset beside Chats and History opens command mode as a call over
the app; End, saying "end", or a swipe down closes it back to where you were. It shows the
Master's last reply large, up to three agents it named (state and title; more as "and N
more"), the line's state, and Mute, Repeat, and End. A question or approval takes the
screen with its two big answers, or a question's one-press answers; Open shows its chat,
and Back to call sets it aside until the next one. "Allow" and "deny" work as on the web,
with the read-back and 3 seconds to say "cancel", counted only while you are not
speaking. Tap an agent to open its chat as a sheet, with its message box; the Master is
told you are looking at it. The words are recognised by the iPhone's on-device speech
recognition, else transcribed by Vendetta; while muted it listens only for "unmute".
Speaking over a reply or a read-back stops it and takes your turn, with the iPhone's echo
cancellation keeping its own voice out; Settings → Talk Over Replies turns that off (or,
on, gives voice mode the same). A quiet tick plays every few seconds while the Master
thinks, until it speaks or you press Stop. A Live Activity shows the line's state and the Master's last line with Mute,
Repeat, and End, so it works from the lock screen while the iPhone listens on in the
background; swiping it away in the background ends command mode.

A video shows its first frame and length; alone in its message it plays in place,
and its full-screen button opens it in the viewer with the same player, still playing.
The viewer pages through every photo and video in the chat (**Photos and Videos** in
the chat's menu): photos zoom, videos have a filmstrip to scrub, frame steps (held, they
repeat), speeds from 0.25× to 2×, mute, Picture in Picture, Share, and Save. On a touch
screen, pinch to zoom, swipe between items, and swipe down to close. A copy Vendetta
removed reads "No longer kept". A video or audio file played once is kept on the device
(1 GiB, the least recently used dropped first) and plays again without loading; a video
the browser can't decode, such as HEVC in some browsers, offers Save instead.

On the iPhone and iPad, the home screen and a project's screen keep their options behind
one round button at the bottom right. Press it and they come out above it, each with its
name: on the home screen New Agent, Chats, plugins' pages such as the Overview and Issues,
Tasks, Schedules, and Settings; on a project's screen New Agent, and that project's Tasks
and Schedules. Closed, the button shows how many agents need you. Tap outside or the
button again to put them away.

**Interrupt**, first in a chat's menu, ends the agent's current turn as Escape
does in its terminal; the agent keeps running, and your queued messages go on.

**Mark as Read** in a chat's menu marks it read, and a manager's whole team with it,
wherever its members run. A project's menu (its header, its row in the projects view,
and its own screen) marks every chat the project shows, muted and exited ones included,
and the bar of several chosen chats marks each, a chosen manager's team with it. A toast
says how many chats it marked; every device follows.

**Delete**, wherever a chat is offered (its menu, a row's, a project's page,
history, and several chats selected at once), asks right there, then stops
the agent if it is idle and deletes it with its chat and history in Vendetta, its
Telegram topics and Discord channels; its files stay. The Master, a kept chat, a
manager whose team still has members, and an agent working or asking are refused,
and the reason shows where you chose Delete.

Once Vendetta accepts a message to a Claude, Codex, or omp agent, its mark under the
bubble says what the agent did with it:

- **Waiting**, with a clock: the agent has not taken it yet, as while Claude holds it
  for its running turn or Codex and omp have not written it to their transcripts.
  While a Claude or omp agent works, **Send now** beside it stops the turn, and what
  waits goes at once as its next turn. A message sent while a question is open waits
  for the question instead, and goes once you answer or cancel it. While Vendetta can
  still keep it from the agent (behind a question, or held by Claude for its turn),
  **Cancel** takes it back; it is never sent.
- **Cancelled**: you took it back before the agent had it.
- **Read**: it is in the agent's input: it started a turn or joined the running one.
- **Not delivered**, in red: the agent will never read it, as when Escape in Claude's
  terminal dropped it, or the agent exited or its conversation was replaced first.
  **Resend**, beside it or in the message's menu, sends the same text as a new message (a voice note's transcript, as
  text), whenever the chat takes a prompt: idle, at work, or exited, which it
  resumes; not while a question or approval waits. Nothing is resent for you.

Messages to OpenCode and Gemini agents, photos and albums, and slash commands
show only how they arrived. A mark the worker forgets, as when it restarts, goes
away; it never turns into Read. On Telegram a dropped message's 👍 turns 👎, with one
"Not delivered" reply to it; Discord sends the reply alone.

**Mute** in a chat's menu, or a row's, silences that agent everywhere (see
[muted agents](messaging.md#talking-to-agents)); `/mute` and `/unmute` in the chat do
the same. A struck-through bell marks it in the list, the chat header, and the
overview. Its chat still updates and counts unread, but it notifies nothing
and leaves the app badge and the browser tab's count; its alerts, and a team member's
approvals, still sound. The
Overview, the home screen's counts, and the status Live Activity still count it. Agents
a manager starts begin muted, and the manager relays what you need.

On iPhone, Vendetta is in the share sheet of Photos and other apps. Share photos, videos,
PDFs or other files (up to ten, 256 MB each), a link, or text, pick the Master, one of the
chats active most recently, or **New chat** in a project, add a message, and tap Send.
Vendetta opens and sends it to the chat once it is connected; a new chat opens its
composer with the files, message, and project filled in. If Vendetta can't be opened, it
sends the next time you open it. The chats listed are those Vendetta had when you last
left it.

A chat's draft keeps its text and attachments on the device until you send it, also
across a relaunch. Tap an attached photo to draw on it (pen, rectangle, ellipse, arrow,
text), crop it, or turn it before it goes. Typing `@` lists the message's attached photos
first: `@Photo 2` names the second attachment, as the agent receives it (album member 2).

**New Agent** opens a full-screen composer. What you write is the new agent's first
message, with photos, files, or a voice note. Videos from the photo library, a paste, or
another app (on iPhone, share one from Files or **Open in** Vendetta) go as videos, which
you and the agent play and mark; the iPhone converts one to MP4 when it must, and sends
one it can't read as a file. Videos and files over 20 MB upload first, up to 256 MB each:
the message shows how far, with × to stop, and **Send again** goes on from there. Whatever
can't be attached says why. The project menu at the top starts in
`conversations` (in a project, that project; past ten projects, a searchable list).
The flame beside it makes the chat ephemeral: it is deleted after it has been idle for
`[auto_delete] ephemeral_after` (30 minutes by default). The chips beside Send pick
Agent or Manager, the provider, the model, and the effort, or leave the provider's own.
**To Master** sends the text to the Master's chat instead and opens it. A new
manager's team runs on `[harnesses.PROVIDER] team`'s model and effort unless it picks
others; change them from the manager's chat. A running Claude or OMP agent switches
model or effort from its chat's Usage & Context: Claude waits for a running turn to end,
OMP takes it only while idle, and later restores keep the new pair. Choosing chats and then New Manager opens
the manager's sheet with them as its team. An ephemeral chat shows a flame by its name
and, while idle, when it goes; **Make Ephemeral** or **Not Ephemeral** in its menu
changes it, and keeping a chat ends it.

Starting opens the new chat at once, your first message in it waiting. Until the agent
takes input, a bar above the composer says where it is: starting, waiting for the agent,
a prompt to answer in its terminal (such as trusting the folder), or that it is taking
longer than usual. If it doesn't start, the bar says why, with **Retry**. Meanwhile
the composer queues what you write; it goes after the agent's first turn. Going back
leaves it starting, its row in the list showing the same, and **Delete** works on it.

The composer writes rich text: bold, italic, strikethrough, code, links, quotes,
bulleted lists, and code blocks, from the text's Format menu (or Cmd+B, I, E, K and
Shift+Cmd+X on a keyboard). They show styled as you write and go as Markdown; pasted
Markdown comes in styled. Once a message runs past one line, the expand button at the
composer's top right opens it full screen with a format bar.

A manager's team folds under it (its team button on the
iPhone, its chevron on the web), remembered on the device; folded, it marks any member
waiting on a question or approval.

An agent may have several managers. It shows beneath each, marked there with the
others' names ("also Docs lead"); elsewhere the mark names them all. Tapping the mark
opens a manager's chat. **Managers…** in a chat's menu adds and removes its managers;
**Remove from Manager** beneath a manager leaves that manager's team, and elsewhere
every team. A choice that would make an agent its own manager is refused.

**Progress**, an agent's todo list, shows in the bar above the composer while the
agent has a plan, finished ones too: done of total and the item in progress. Tap or
click it for every item, each with the agent or reply doing it and the change holding
its work, and a reply button that quotes the item in the composer, as replying to a
message does; the agent learns which item you mean. In the chat, a plan shows once in
full when the agent makes it, then one short line per change: done, started, added,
removed. The bar shows no tool call.

**Subagents** a Claude, omp, or Codex agent runs show above the composer while they work, background
ones after its turn ends too: each one's task, type, model, what it is calling now, and
how long it has run. Tap or click one for what it is doing: its status, when it started,
and its calls in flight.

Agents link other chats, or one reply in one, as `vendetta://conversation/…` links,
as a manager does for its team's results. Tapping or clicking one opens that chat, scrolls to the
reply, and highlights it for a moment; a reply no longer there opens the chat at its
end and says so.

A voice note that fails to send, is refused, or whose connection dropped before
Vendetta confirmed it stays in the chat, marked, with Retry, until you send or discard
it, across restarts too. In the web client, leaving a chat while recording keeps the
recording there unsent.

A message sent on a link quiet for 15 seconds checks it first: a ping, then a fresh
connection if nothing answers. Within about 11 seconds it is sent or reads "Offline.
Not sent."; Retry sends it again. A message, Stop, or Interrupt whose connection
dropped before Vendetta answered goes once more when the app reconnects, under the
same ID, so Vendetta runs it at most once. A message unanswered again reads "Not
confirmed", and Retry asks before sending it again, as safely, or discarding it. A
message Vendetta took but lost in a restart before the agent had it goes again by
itself, with its attachments, which the device keeps until then; one it can no longer
send reads "Not sent".

**Marks** reply to an agent's photos, videos, and audio files: Mark, in the media
viewer (on the web also in a message's menu and on an audio file), opens that reply's
media to draw boxes and highlights, mark frames, times, and In and Out segments, each
with a typed or spoken note, numbered across the reply. Send goes with optional words
or a spoken reply, and one picture per marked photo or frame showing the numbers. The
draft stays until the agent accepts the send; a refused or failed one goes again whole
with Retry.

Final replies are outlined. Settings can collapse what agents write between your
prompt and their final reply into one row, which still shows the newest line
while the agent works. A prompt the agent got elsewhere, from the Master, its
terminal, or a schedule, shows in its chat too.

Replying to a message, an in-between response included, works as in
[Talking to agents](messaging.md#talking-to-agents): the agent gets its text as quoted context.

Pages an agent links (see the `vendetta-pages` skill) open inside the chat. A
page can send the agent a message, which the chat shows with the page's title,
and keep its state in `<page>.state.json` beside it, which the agent can read
and edit too. Pin a page you reuse, such as a release checklist: the chat keeps up
to ten pinned pages above its messages, and a page the agent rewrites stays
pinned with its new content. Agents link a page by its web link, which
`vendetta page link FILE` prints: `https://<app address's host>/?page=<name>`, the
address your worker says the app endpoint is reached at. In a terminal it opens the page
in the web client, sending and saving included; in the apps it shows the page in the
chat. Without a worker or an app endpoint it prints a `file://` link. `vendetta page check FILE` reports, one fixable line each, what would
keep a page from working: a file outside the pages folder or over 1 MiB, network loads,
browser storage, or a missing viewport, title, or dark colours.

Put a page or an app you use on your Home Screen with Add to Home Screen, in a page's
viewer or menu, a chat's pinned pages, or an app in use. Your pins are the same on every
device, and listed in Settings → Home Screen. On the iPhone, add the Vendetta Pins
widget to the Home Screen or Lock Screen and pick the pins it shows (edit the
widget). In the browser, each pin opens at `/?pin=<name>` and installs as its own web app:
open it, then use the browser's Install, or Share → Add to Home Screen in Safari. Opening a
pin shows its page full screen without the chat, still live: it keeps its state and sends
to its chat. Under an app's name the widget shows the line the app keeps for it, such as
today's sets in the gym log; a page sets one by saving a `glance` string in its state. The
widget shows what the app last had while it was connected.

Agents can sound an alert, such as "back to work in 20 minutes", with
`vendetta alert TEXT [--in 90s | --at 14:30] [--sound ping|chime|bell|alarm]`,
or start a timer, such as a break between tasks, with `vendetta timer 90s
[TEXT]` (see the `vendetta-alerts` skill). It arrives in the agent's chat, or the
root chat outside an agent, named by the script's systemd unit or file name. A script
an agent starts detached alerts in that agent's chat when started with
`VENDETTA_AGENT="$(vendetta agent key)"` in its environment. It plays its sound even
with notifications muted:
live on a device in the foreground, and as a time-sensitive push on the others: the
iPhone app's when `[plugins.app.apns]` is set up, a browser's once Push
notifications is on in its Settings. One
set ten seconds or more ahead shows in the chat at once as a countdown, which
you can cancel there; `vendetta alert --cancel ID` cancels it too. Outside its chat
a banner tinted by its sound shows the alert for 8 seconds: tap it to open the chat,
or swipe it up. Pending
alerts live in the worker's memory; restarting it drops them.

While the iPhone app or a web client's tab is open on a chat, a new message for another
chat shows as a banner at the top for 5 seconds, never as a system notification: tap it
to open that chat, or swipe it up.

On an iPhone, Live Activities show agents on the lock screen and in the Dynamic
Island, when `[plugins.app.apns]` is set up. The status activity is always
there: how many agents need you (else how many work), counted as the Overview counts
them (muted agents too), and a row per busy project in its colour with its counts,
projects needing you first, then the busiest, up to three and "+N more". With room
left, the question or approval waiting longest follows (its text only with `preview`
on). Beneath, how much usage is left, a row per window: with one provider its weekly and
5-hour windows ("Claude 70% left · wk resets Wed 09:00", "62% left · 5h resets 14:20"),
with Claude and Codex both, each one's weekly, the figures the Overview's usage strip shows,
in the attention colour under 20%; under 10%, with nothing needing you, the compact
Dynamic Island shows it too. With nothing going on it says "All quiet". It
starts again by itself before iOS's 8-hour limit, and when you open the app and find
none. Settings → Notifications → Live Activities turns it off on that iPhone, shows
whether iOS allows them, and says whether the iPhone has registered. An agent can show its own, such as a training's set, progress,
and rest countdown, with `vendetta live start TITLE [--subtitle …] [--status …]
[--progress 3/5] [--countdown 90s | --count-up] [--counter LABEL=VALUE] [--icon
SYMBOL]`, then `vendetta live update` and `vendetta live end [--after 5m]` (see the
`vendetta-alerts` skill); it ranks above the status activity and ends with its agent.
At most four show at once. Tap either to open its chat.

Typing `/` in a chat suggests the commands that chat can run: its agent's own,
as the running Claude Code or OMP lists them (skills, plugins, and MCP prompts
included), or as its provider's release defines them, and Vendetta's. Other providers
list only Vendetta's. Commands that open a terminal picker or quit the agent are left
out.

## Connecting

The plugin serves the app protocol on a loopback port. Publish that port
privately, for example on your tailnet, and pair each device once:

```toml
[plugins.app]
public_url = "wss://workstation.your-tailnet.ts.net:8743/v1"
```

```sh
tailscale serve --bg --https=8743 http://127.0.0.1:8743
vendetta app pair      # scan the QR in the app (with qrencode, or the printed link); the code works once, within 10 minutes
vendetta app devices   # list paired devices
vendetta app revoke ID # disconnect a device
```

With `[plugins.tailscale]` ([plugins](plugins.md#tailscale)) you skip the `tailscale serve`
line: the plugin serves the port, and `https://vendetta-HOST.your-tailnet.ts.net/` beside
it, which devices are given in place of your `public_url` once a tailnet admin approves it.

Every connection needs a paired device token. Messages and media stay in the
plugin's memory, apart from the private cache of files handed to agents; each device
keeps its own history. Pins and chat pictures persist.

## Web client

The same port serves the web client: open
`https://workstation.your-tailnet.ts.net:8743/` and enter the server and code from
`vendetta app pair`. `install.sh` builds it (with Bun) into
`~/.local/share/vendetta/web`; `[plugins.app] web` points elsewhere.
Each browser is its own paired device and, once you enable them in Settings, shows
desktop notifications while its tab is in the background. Push notifications, also in
Settings, reach it with no tab open, as the iPhone app's pushes do, and a click opens
the chat; on an iPhone the web client must be added to the Home Screen first. Reading
a chat, on any device, or answering its question removes its notifications on the
iPhone and updates its badge; an open web client closes its own. With exited agents
hidden, the chat list still shows an exited agent's chat until you read its replies, so a
finished task's answer waits there and on the badge.
It keeps attachments not yet sent and voice notes Vendetta has not accepted apart
from downloaded files, of which it keeps the most recently used 256 MiB, and videos and
audio files played once apart again, up to 1 GiB; it asks the browser not to evict its storage.
On a touch screen it takes the iPhone app's gestures: swipe a message right to reply;
swipe a chat right for Read, or left for Delete, Stop, Pin, and Voice Note; a history
row left for Resume, Delete, and Keep; a task right for Done or left to snooze it to
tomorrow; swipe the calendar to change the day; pull the lists, Tasks, and Schedules
down to refresh; and drag pins by their grip to reorder them. A mouse and the
keyboard keep the menus and buttons.
Single keys act whenever no text box has the caret; Escape leaves the message box and Enter
puts the caret back. Opening a chat with the mouse puts the caret in its box, unless you are
typing somewhere else; opening one from the keyboard leaves it out, so the next key goes on.
Each sidebar screen has a letter: Overview (O), Calendar (C), Tasks (T), Schedules (R),
Sharing (E), Settings (S), Master (M), Chats (L), History (H), the Tree (U) and Projects (P)
layouts, New agent (N), Select agents (X), Talk to Master (V), Command (K), and Mark all as
read (Shift+R). A plugin's screen takes the letter its plugin asks for when it is free
(Resources: F), else the first free letter of its name, or else the last free letter, and
keeps it as more plugins arrive; the server gives it, so it is the same letter in the
chooser. Rebinding a key to a plugin screen's letter gives that screen another. Every list numbers its rows the same way:
1–9 open the first nine, then A and a digit the next nine (A1–A9), then B, Q, W, Y, and Z.
Those six letters belong to no screen. A letter waits a moment for its digit. Backspace or
Alt+Left goes back: out of a project in the list, then off the screen. `/` goes to the search.
With shortcut hints on, each screen and row shows its key in a column at the right. Ctrl+K (Cmd+K on a Mac) jumps to any
chat or project by a few letters of its name or project's, names holding what you typed first
and the last used of them first; with nothing typed it lists what
you opened on this device, last first, with the chat open now second, so Ctrl+K Enter goes
back to the one before. The chat list keeps the open chat selected and in view, unfolding its
project and team. Alt+Up and Alt+Down step through the list,
Alt+R marks the chat read, Shift+Enter outside a text box
sends the open chat's message (in the box it is a new line), and `?` outside a text box shows
every shortcut. Settings → Shortcuts rebinds,
clears, or resets each one, the list's letters too, and refuses a key another action has;
this browser keeps them.
In the composer, Cmd+K links selected text only.
Its address with `?conversation=HASH&reply=ANCHOR` (`reply` optional) opens that chat
at that reply; Telegram and Discord link there when they have no message of their own.

## iOS app

The app lives in `ios/`: a SwiftUI app and `VendettaKit`, its protocol state. There is
no App Store build yet. Build an unsigned IPA on a Mac, and sign it on the device (for
example with Feather) or with your own account:

```sh
cd ios
make project                                   # regenerate the Xcode project (XcodeGen)
make mobile-build-ipa IPA_OUTPUT=$PWD/Vendetta.ipa
```

### Signed builds from CI

Every `ios` workflow run (`.forgejo/workflows/ios.yml`, on the Mac runner) builds the
unsigned IPA, signs it with each signing identity (`ios/scripts/ci-sign.sh`, using
`sign-ipa.sh` and a pinned `rcodesign`), and publishes each as an install page on R2
(`ios/scripts/publish-ota.py`):

```
https://ipa.gngeorgiev.dev/<prefix>/<version>/<build>/<sha256>.html
```

Each identity signs with its own profile's bundle ID, team, push environment, and optional
`display_name`, so each gets its own link: prefix `adhoc/dev.gngeorgiev.vendetta.dev` is the
owner's "Vendetta Dev", a separate app beside the TestFlight one. The links are in the run's `summary.txt` on
the `ci-logs` branch (`install NAME: URL`). The
version is `VERSION` plus the build, and the build is the run number plus 34.
Signing runs whenever an IPA was built, even if a test failed.

Repository secrets:

| Secret | Holds |
| --- | --- |
| `IOS_SIGNING_<NAME>` | One identity: JSON with `p12` and `profile` (base64), `password`, `prefix` (its R2 folder), and optional `share_profile` (base64) and `display_name` |
| `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY` | S3 key pair of a Cloudflare token with R2 object read and write on `gngeorgiev-ipa` only |
| `IOS_APPSTORE_SIGNING` | The App Store identity: JSON with `p12`, `profile`, and `share_profile` (base64) and `password` |
| `ASC_API_KEY` | App Store Connect API key: JSON with `key_id`, `issuer_id`, and `p8` |

With both App Store secrets set, every run also signs the build with the App Store profile
and uploads it to TestFlight (`ios/scripts/testflight-upload.py`, App Store Connect's build
upload API); `summary.txt` says `testflight: uploaded` or `FAILED`. Runs with `test_prefix`
skip it. Store them with `set-signing-secret.py appstore DIR` and `asc-key DIR`.
The App Store Connect app is "Vendetta Terminal" (the store name "Vendetta" is taken); the
home screen shows "Vendetta".

The share extension (`VendettaShare.appex`) is signed with `share_profile`, a profile for
the app's bundle ID plus `.share`; an identity without one installs without the extension.
Both profiles need the App Group `group.` plus the app's bundle ID
(`group.dev.gngeorgiev.vendetta`, `group.dev.gngeorgiev.vendetta.dev`), through which the
extension hands shares to the app. App Groups are created and assigned to App IDs in the
developer portal; App Store Connect's API cannot. Changing an App ID's capabilities
invalidates its profiles: make new ones and store the identities again.

To add an identity, put its `adhoc.p12`, `adhoc.password`, `adhoc.mobileprovision`, and
optionally `share.mobileprovision` and `display_name` in a folder and store it under its own
prefix, with a Forgejo token on stdin:

```sh
ios/scripts/set-signing-secret.py adhoc /path/to/folder adhoc/dev.gngeorgiev.vendetta.dev < forgejo-token
```

The next run signs with it too. Run the workflow by hand with `test_prefix` (for
example `ci-test`) to publish under that folder instead.

The Mac keeps the run's checkout and its builds in `~/Library/Caches/vendetta-ci/ios`, so a
run builds only what changed; past 30 GB they start over. Run the workflow by hand with
`clean` to build from scratch.

## One protocol

[app-protocol.md](app-protocol.md) describes the protocol. The server
does the work clients would otherwise repeat: it cleans titles, turns question
menus and Progress into data, with what changed between lists, splits a running turn into responses, marks
buttons, extracts links and the prose to read aloud, sorts history, checks
schedule times, expands @-mentions, and tells clients which transcript history
repeats a live message. The clients only render.

The message types are Rust structs in `crates/app-wire/src/lib.rs`;
typeshare generates `web/src/kit/wire.ts` and the iOS kit's `Wire.swift` from
them. `fixtures/app/` holds frame sequences the server builds, with the state a
client must reach; both clients' tests replay them.
