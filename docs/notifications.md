# Notifications

The worker alerts you when an agent finishes a turn, asks a question, requests approval,
or fails. Routine tool calls and idle sessions don't alert. Alerts never send input or
approve anything.

```toml
[notifications]
include_title = false # opt in for desktop and phone: titles may contain private text
include_reply = false # opt in for desktop and phone: the start of the reply
                      # (the HUD, on this host only, always shows both)
label = ""            # optional host name shown in each alert
```

```sh
vendetta notify start   # the worker, detached; repeated starts are harmless
vendetta notify status  # its plugins, and whether an install replaced its binary or an attach pane's
vendetta notify test    # a test to every destination, and which plugins delivered it
vendetta notify memory  # what holds the worker's heap, by the code that allocated it
vendetta notify stop
vendetta notify run     # foreground, for a service manager
```

The worker applies a saved config by itself, plugins turned on or off included
([Configuration](configuration.md)). `notify start` logs the worker and its plugins to
`~/.local/state/vendetta/notifications/worker.log`; `notify run` logs to standard error,
such as the systemd journal, and under launchd to that same file. To run it at login, see
[Run at login](https://docs.vendetta.sh/running/run-at-login/).

When an install replaces the binary a running worker uses, `notify status`, the
[overview](overview.md), the apps, and the chooser say **Restart the worker** until
you do.

Where alerts go:

- **The apps**: a push to the iPhone app and to browsers with Notifications on
  ([apps](apps.md#notifications)), and a banner in an open app for another chat.
- **Telegram and Discord**: the agent's topic or channel ([messaging](messaging.md)).
- **The desktop**: the [HUD](hud.md#desktop-hud)'s notifications card, or
  [desktop alerts](#desktop-alerts).
- **ntfy**: a push to any phone ([ntfy](#ntfy)).

## Muted agents

A muted agent's chat stays current, but nothing it sends makes a sound: Telegram
delivers silently, Discord suppresses notifications, and the apps send no push, leave
it out of the app badge and the browser tab's count, and count nothing it sends while
muted as unread. A struck-through bell marks it.
Its own `vendetta alert` and `vendetta timer` still sound, and so does an approval, a
sign-in or a first setup it waits on, since only you can complete one.

Mute or unmute with **Mute** in a chat's menu, `/mute` and `/unmute` in messaging, **d**
in the chooser, or `vendetta agent mute KEY` and `unmute`. Agents a manager starts begin
muted: their finished turns, questions, and errors go to the manager, which tells you
what matters ([Managers](master.md#managers)). A muted agent with no manager alerts
nobody.

A muted [group chat](groups.md#alerts-and-mute) alerts you of nothing itself. Its agents' questions and
approvals come from their own chats, muted or not on their own.

History lists muted agents in a section of their own below the rest, and every search
ranks them after the unmuted.

## Manager updates

A manager's reply to a team update ([Managers](master.md#managers)) is quiet by default: it
shows in its chat, and alerts you only when the manager flags it (`vendetta agent notify`); a
flagged reply also rings, on the iPhone and in browsers with Notifications on. **Manager updates** in
Settings (or `vendetta agent team-updates on`) makes every manager's reply alert like any
reply. A manager's own **Notify on team updates** or **Quiet team updates** in its chat
menu (or `vendetta agent team-updates AGENT on|off`) overrides the global setting, and
stays when the global setting changes. A muted manager, a muted sub-manager included,
always gets quiet updates: its replies never reach you or its managers unflagged. A change
applies from the next update sent, not the turn under way. While a manager's updates are
quiet, its routine replies fold into one "N routine team updates" row in its chat, which
opens to the cards and replies, and they never count as unread, show in the chat list's
preview, or move its place in the list. Managers in a sandbox follow the same global
setting and take their own override the same way.

## Quiet notes

A note the worker writes in an agent's chat, such as "Reloaded to pick up new tools", is
quiet: it shows in the chat, but sounds nothing, sends no push, and never counts as
unread. Telegram and Discord send it silently.

## Unread

A chat counts unread replies until you open it, or mark it read: **Mark as read** in its
menu (a manager's whole team with it), a project's menu, **Alt+r** in the chooser, or
**Shift+R** in the web app for every chat. Every device follows. A chat
left open counts as read only while you look at it: on screen, its window or terminal focused,
and used in the last two minutes. The chooser goes by its keys alone in a terminal that reports
no focus, such as tmux without `focus-events on`. The app badge, project
dots, and the browser tab count every unmuted chat's unread replies. With exited agents
hidden, a chat whose agent exited stays listed, and counted, until its replies are read,
so a finished task's answer waits for you. A quiet reply, a turn's running progress and a
muted chat's replies count nothing.

## Alerts and timers

Agents can sound an alert on your devices, now or up to a day ahead, or start a timer
the apps count down (the `vendetta-alerts` skill teaches them):

```sh
vendetta alert "Back to work" --in 20m --sound chime   # or --at 14:30; ping, chime, bell, alarm
vendetta timer 90s "Next set"
vendetta alert --cancel ID
```

An alert arrives in the agent's chat, or the Master's outside an agent. A script an agent
starts detached alerts in that agent's chat when started with
`VENDETTA_AGENT="$(vendetta agent key)"`. It plays even with notifications muted: live on
a device in the foreground, and as a time-sensitive push on the others. One set ten
seconds or more ahead shows in the chat as a countdown you can cancel. Outside its chat a
banner tinted by its sound shows it for 8 seconds. Pending alerts live in the worker's
memory; restarting it drops them. An agent in a sandbox can't sound one.

## Live Activities

On an iPhone with push set up ([The iPhone app](https://docs.vendetta.sh/running/iphone-app/)),
the lock screen and Dynamic Island show a status activity for all your agents, muted ones too;
a muted one out of usage and the chats you snoozed or settled count nothing. An agent that waits alone
leads with its name, the machine it runs on, and since when it waits ("since 09:26", "since Mon"), then what
it asks (only with `preview` on), up to two answer buttons and Open. When several wait it leads with
"3 need you", with "12 working" beside it, then the two longest waits; tap a row to open its chat, or hold
the island to answer there. An approval's answers are Allow and Deny, both behind Face ID, and they show only
where all it asks can be read, so an edit is opened instead; in the island a second approval offers Allow alone. An answer sends what the chat's card sends, and one
that does not go through says so on the activity. When nobody waits it says "12 working" or
"Nothing running", with a row per plan: how much is used and when it resets. The bar turns amber
at 80% used and red at 95%. Only a question, an approval, a secret request, a mention, an alert, or
a reply its agent flagged makes a sound; any other reply arrives silently. **Settings → Notifications → Live Activities** turns it off on that iPhone.

An agent can show its own, such as a training's set and rest countdown, ranked above the
status activity and ended with the agent. At most four show at once; tap one to open its
chat.

```sh
vendetta live start "Push day" --subtitle "Bench press" --progress 3/5 --countdown 90s
vendetta live update --status Rest --counter Sets=3
vendetta live end
```

## Desktop alerts

The `desktop-alerts` plugin shows each alert as a desktop notification: `notify-send` and
a notification daemon on Linux, Notification Center on macOS. They cover the HUD, so they
are off until you add the table.

```toml
[plugins.desktop-alerts]
```

- Start the worker from your graphical session so `notify-send` reaches D-Bus.
- Alerts carry the provider, the event, and your `label`; the title and start of the
  reply only when `[notifications]` enables them.
- Each is tried three times, 3 s each, within its 60 s, and not replayed after downtime.

## ntfy

The `ntfy` plugin pushes each alert to an [ntfy](https://ntfy.sh) topic.

```toml
[plugins.ntfy]
url = "https://ntfy.example.com/my-protected-topic"
token = { env = "VENDETTA_NTFY_TOKEN" } # or { command = [...] }, { secret = "pass://…" }; optional
app_links = false     # tapping opens the chat in the Vendetta app
```

- Use a protected topic; an obscure name is not access control. The token is read when
  the first alert goes out, and again a minute after a failed read.
- Self-hosted servers need `upstream-base-url: "https://ntfy.sh"` for timely iPhone
  delivery ([details](https://docs.ntfy.sh/config/#ios-instant-notifications)).
- Alerts carry the provider, the event, and your `label`; the title and start of the
  reply only when `[notifications]` enables them; never prompts or paths.
- Alerts expire after 60 s, are tried three times, and are not replayed after downtime. A
  turn that ends while the worker restarts, within five minutes, is told once it is back.
- With the [app plugin](apps.md) on, an alert waits until the agent's chat shows what it
  announces, up to 12 s, so the push never beats the message.
- Each computer's `ntfy` sends that computer's alerts only: with a
  [coordinator](coordinator.md), set it for all in [`[[shared]]`](coordinator.md#shared-settings).
  Alerts of a host Vendetta made go to the computer that made it, six a minute at most.
