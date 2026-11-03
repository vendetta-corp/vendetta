# Notifications

The notification worker alerts you when an agent finishes a turn, asks a question,
requests approval, or fails. Routine tool calls and idle sessions don't alert, nor
do muted agents (`muxscope agent mute`): a muted team member's alerts go to its
[manager](master.md#managers), whose replies to them alert you only when it flags
one as needing you. Their own
`muxscope alert` and `muxscope timer` still sound. Alerts never send input or approve
anything.

```toml
[notifications]
hud = true            # in the HUD's notifications section; the default
desktop = false       # notify-send and a notification daemon; Notification Center on macOS
include_title = false # opt in for desktop and phone: titles may contain private text
include_reply = false # opt in for desktop and phone: the start of the reply
                      # (the HUD, on this machine only, always shows both)
label = ""            # optional machine name shown in each alert

[notifications.ntfy]  # optional phone delivery
url = "https://ntfy.example.com/my-protected-topic"
token_env = "MUXSCOPE_NTFY_TOKEN" # names the variable, not the secret
app_links = false     # tapping opens the chat in the Muxscope app
```

```sh
muxscope notify start   # detached; repeated starts are harmless
muxscope notify status
muxscope notify test    # send a test to every destination; needs the worker for the HUD
muxscope notify stop
muxscope notify run     # foreground, for a service manager
```

With [`[plugins.hud]`](hud.md#desktop-hud) enabled, alerts go to its notifications
card, at the bottom of its column, where each shows for a few seconds and the card
keeps the recent ones; the worker keeps them in memory only. Without the HUD, turn on
`desktop` or ntfy. Desktop alerts cover the HUD, so they are off unless
`desktop = true`.

Start the worker from your graphical session so desktop alerts reach D-Bus.
Restart it after changing configuration or credentials.

To run it at login on Linux, write a systemd user service around `muxscope notify run`
with `Restart=always` and `RestartSec=5`. Stop or restart it through
`systemctl --user`, since `notify stop` alone would be restarted. On macOS, `install.sh`
already runs it through launchd.

`notify start` logs the worker and its plugins to
`~/.local/state/muxscope/notifications/worker.log`; under a service manager,
`notify run` logs to standard error, such as the systemd journal
(`journalctl --user -u <unit>`).

**ntfy notes:**

- Use a protected topic; an obscure name is not access control.
- Delivery needs only outbound HTTPS and `curl`.
- Self-hosted servers need `upstream-base-url: "https://ntfy.sh"` for timely
  iPhone delivery
  ([details](https://docs.ntfy.sh/config/#ios-instant-notifications)).
- Alerts carry the provider, the event, and your `label`, and the title and start of
  the reply only when you enable them. They never carry prompts or paths.
- Delivery is best-effort: alerts expire after 60 s and are not replayed after
  downtime.
- With [`[plugins.messaging.app]`](apps.md) configured, an alert waits until the
  agent's chat shows what it announces, up to 12 s, so the push never beats the
  message.
