---
title: Troubleshooting
description: What to check when an agent shows as unknown, pairing fails, pushes do not arrive, the worker will not start, and other symptoms, each with its cause.
---

Symptoms and their causes. Start with these three commands; most answers below come from one of them.

```sh
vendetta status          # the worker, config, plugins, and coordinator, and what fixes each problem
vendetta config check    # is the config valid, each plugin's settings included
vendetta snapshot        # every agent as JSON, with where its state came from
```

The worker and its plugins log to `~/.local/state/vendetta/notifications/worker.log`, which each `vendetta notify start` empties. Under systemd they log to the journal: `journalctl --user -u vendetta-notify.service`.

On a Mac, launchd's services log to files only you can read:

| Service | Log |
| --- | --- |
| Worker and its plugins | `~/.local/state/vendetta/notifications/worker.log` |
| Scheduler | `~/.local/state/vendetta/schedules/scheduler.log` |
| Coordinator | `~/.local/state/vendetta-coordinator/coordinator.log` |

```sh
tail -f ~/.local/state/vendetta/notifications/worker.log
```

A log that passes 4 MiB moves to the same name ending `.old`, replacing the one before.

## Agents

### How state is read

Agents are found among your processes by rules each harness declares, and placed in their tmux pane by process ancestry; agents outside tmux are grouped by git project. Integrations write small status records to `~/.local/state/vendetta`, each counting only while its process is alive with the same start time, so a reused PID never inherits another agent's state. A harness whose status is its transcript, as Codex's, is read from there when no hook reports. An agent never becomes idle just because it went quiet.

`vendetta snapshot`'s `source` field says where each state came from: `hook`, `extension`, `plugin`, `transcript`, or `process`. A helper that cannot run logs why to `native-failures.log` in the state folder, and the worker repeats it in its log. If a title looks wrong, compare it with `tmux list-panes -a -F '#{pane_id} #{pane_title}'`; agents outside tmux take their title from the conversation, else their project's name.

### An agent shows as unknown

Its :term[integration] is not loaded. An agent without one is still found and titled, but reports no state and takes no remote input. `vendetta snapshot` shows `"source": "process"` for it.

| Provider | Fix |
| --- | --- |
| Claude Code | `vendetta install claude`, then restart Claude and resume. It needs Claude Code 2.1.336 or newer; `install.sh` skips an older one with a note. |
| Codex | `vendetta install codex`, then trust the hooks under `/hooks` in Codex. Without hooks, Codex state falls back to its rollout files. |
| omp | `vendetta install omp`, then restart omp and resume. `/reload` does not reload extensions. |
| OpenCode | `vendetta install opencode`. It needs OpenCode 2.6 or newer. |
| Antigravity CLI | `vendetta install agy`, then restart agy. |

Agents that were running when you installed need a restart to load the integration.

### omp reports no state on macOS

Its extension reads `/proc`, which macOS does not have. Those agents are listed and report no state there. The other providers report state on macOS.

### An OpenCode agent says "Needs OpenCode 2"

Its terminal runs OpenCode 1. Upgrade OpenCode, then start it again.

### An agent is not listed

- It runs inside a tmux server other than the one Vendetta serves. The worker serves one: tmux's default, or `[plugins.terminal-tmux] socket`.
- Its environment names another Vendetta state directory (`XDG_STATE_HOME` or `HOME`).

### An agent refuses a message

| Cause | What to do |
| --- | --- |
| A question or an approval is open | Answer it first. While a permission dialog is open the agent takes no remote input. |
| Its state is unknown | Load its integration, above |
| Codex or Antigravity CLI outside tmux and Kitty | Their prompts are typed into a terminal, so they need a terminal. See [Terminals](/running/terminals/). |
| It runs in a sandbox whose link is down | It shows as unreachable and refuses input until the link is back. Nothing is queued. |

A refused message is never sent again for you. In the apps, **Resend** sends it as a new message.

### The first prompt never arrived

A prompt sent to an agent that is still starting is held in the worker's memory and sent once the agent takes input. A worker restart before then loses it, and a note on the conversation says it was not sent. A restored agent waiting for approval holds up to 16 prompts the same way; after a restart you are told how many were lost. Send them again.

### An agent shows "Login expired"

Its last turn ended on its provider refusing the login. When another session has renewed the login since the agent started, the worker restarts it once and sends the refused prompt again, with a note in its chat; one you started by hand in a terminal is yours to restart. Otherwise sign in again (`/login` in Claude), then restart the agent from the apps, the chooser, or `vendetta agent restart KEY`.

### A message waits, or reads "Not confirmed"

The device lost its connection. A message that waits goes by itself when the server answers and the app is open; **Cancel** takes it back. One that was sent and not seen to arrive goes again by itself, and runs once. "Not confirmed" means Vendetta can no longer say whether it arrived, as after many days or once you paired the device again, or that three connections in a row ended before it answered. **Retry** says first whether it may run twice: then check the chat.

## The worker

### A command says the worker is not running

```text
The Vendetta worker is not running; start it with `vendetta notify start`
```

The chooser, the apps, and every plugin get their agents from the worker. Start it, or see [Run at login](/running/run-at-login/).

### `notify status` says the worker runs a replaced binary

An install replaced `vendetta` while the worker kept running the old one. Restart it, on Linux: `systemctl --user restart vendetta-notify`, or `vendetta notify stop`, then `start`. On a Mac: `launchctl kickstart -k gui/$(id -u)/dev.vendetta.notify`. See [Upgrade](/running/upgrade/).

### A command says "Control protocol mismatch"

The command and the worker are different builds. Restart the worker on the installed binary, as above.

### The worker will not start

| What you see | Cause |
| --- | --- |
| "Notification worker is already running" | One already holds the lock. `vendetta notify status` shows it. |
| "XDG_RUNTIME_DIR is required for the control socket" | On Linux the control socket lives under `XDG_RUNTIME_DIR`, and this shell has none. Start the worker from a login session or a systemd user unit. |
| The config is refused | `vendetta config check` says what is wrong, such as a bad plugin name, an empty `command`, no `command` for a plugin Vendetta does not ship, or two enabled plugins with the same role. |
| It stops and comes straight back, or will not stay stopped | A systemd unit or launchd runs it. Stop it there. |

### A config change did nothing

A file with an error changes nothing: the worker keeps the last good config, logs the error, and sends you an alert. Run `vendetta config check`. A token changed outside the file, in your password manager or in what a command prints, is read again when its plugin restarts: restart the worker.

### A plugin is stuck

`vendetta notify status` shows each plugin's state.

| State | Cause |
| --- | --- |
| `starting` | It has not reported yet. For a plugin of your own: it never called `report_health`, or a wrapper forked it instead of using `exec`. |
| `unavailable` | It exited and waits to restart, could not start, or reported this itself. The log says why. The shortcuts plugin is `unavailable` on Linux while no Hyprland runs. |

## Pairing and the apps

### Pairing fails

| Message | Cause |
| --- | --- |
| "The pairing code expired" | A code lasts 10 minutes. Run `vendetta app pair` again. |
| "Invalid pairing code" | A wrong code. Five wrong tries discard the pending code; make a new one. |
| "No pairing is pending" | The code was already used, discarded, or never made on this host. A code works once. |
| "App device limit reached; revoke a device first" | 16 devices are paired. `vendetta app devices`, then `vendetta app revoke ID`. |
| "That isn't a Vendetta pairing code." | What you pasted is not a code or a pairing link |
| Nothing connects | The device cannot reach `public_url`. Check that the port is served and that the device is on your tailnet or behind your proxy. See [Publish](/running/publish/). |

For a person's device, the code comes from their Vendetta: `vendetta people connect NAME`.

### The address shows no web client

The web client is a program of its own. On the host that is to serve it, run `vendetta plugin install web` and `vendetta web setup`, and open `http://127.0.0.1:8742` there. To open it from other devices, publish it and set `web_address`: see [Publish](/running/publish/#the-web-app). A host's own address then leads there.

### The web client says a server refuses its address

That host takes pages only from its `[plugins.app] web_address` and from `http://127.0.0.1:8742` on itself. Set `web_address` there to the address you open the web client at.

### Voice mode is missing, or voice notes are refused

Voice needs `[plugins.speech.transcription]`. Without it the apps hide voice mode and say "Voice is off: Vendetta has no transcription set up." Recordings that are not 16-bit mono WAV also need `ffmpeg` 6.0 or newer on the host that receives them; a voice note refused with "ffmpeg is not installed on HOST" names that host, and the command that installs it. See [Voice](/using/voice/).

### Keyboard shortcuts do nothing in the web client

A keyboard extension such as Vimium takes the keys first. Exclude the web client's address in the extension's settings, or turn the extension off there.

### The apps open on the chat list, with no overview

`[plugins.dashboard]` is off.

## Notifications

### No push on the iPhone

- `[plugins.app.apns]` is not set up, or its key belongs to another team than the one that signed the app, as with the TestFlight build. See [The iPhone app](/running/iphone-app/#push-notifications).
- `curl` on the host has no HTTP/2.
- Notifications are off for the app in iOS. Settings in the app shows **Enable Notifications** or **Enable in Settings**.
- The chat is muted. A muted chat pushes only its agent's alerts, and agents a manager starts begin muted.
- The app is in the foreground on that device, which shows the message instead.

### No Live Activity

Live Activities need the same APNs setup. The app's Settings → Notifications says which it is: "Vendetta on your computer can't show Live Activities: it needs APNs set up.", or **Allow in iOS Settings** when iOS has them off.

### No notification in a browser

Turn on **Notifications** in the web client's Settings, in that browser. The line under the switch says whether they come with no tab open or only while a Vendetta tab is open.

- Brave refuses push until **Use Google services for push messaging** is on at `brave://settings/privacy` and Brave is restarted (it offers a Relaunch button). The browser's console shows `AbortError: Registration failed - push service error`. Shields makes no difference.
- `[plugins.app.web_push] enabled = false` turns pushes off for every browser, which then notifies only while a tab is open.
- On a Mac, macOS must allow the browser's notifications too: System Settings → Notifications → the browser. When macOS denies them, the page can't tell.
- A Focus can hold them back.

### No ntfy alert

```sh
vendetta notify test
```

It fails when ntfy does. Check the topic's URL and token. Alerts expire after 60 seconds, are tried three times, and are not replayed after downtime. A self-hosted ntfy server needs `upstream-base-url: "https://ntfy.sh"` for timely iPhone delivery.

### No desktop notification

Desktop alerts are off until you add `[plugins.desktop-alerts]`. On Linux they also need `notify-send`, a notification daemon, and a worker started from your graphical session so it reaches D-Bus.

## Terminal

### <kbd>Alt</kbd> <kbd>s</kbd> does nothing in tmux

- No key is bound until `[plugins.terminal-tmux.keys]` names it. Check with `tmux list-keys -T root M-s`, and the worker's log for the keys table.
- The config has no `[plugins.terminal-tmux]`.
- You are in a tmux server other than the one the worker serves. A chooser started there says so.
- With tmux inside Kitty under a non-Latin keyboard layout, add the mappings from `integrations/kitty.conf`.

### Text like `?62;22c` appears in a pane over SSH

Over a slow connection the terminal's replies to tmux arrive in pieces, and a very short `escape-time` makes tmux type them into the pane. Set `set -sg escape-time 50`.

### A desktop-wide key does nothing

`vendetta notify status` shows the shortcuts plugin. On Linux it needs Hyprland with its Lua config; on macOS the Vendetta app must be running. A key set for two actions is refused, and a name nothing offers is noted in the log.

## Schedules

### A schedule stopped running

A failed or uncertain run disables its schedule until you look. Check `vendetta schedule history --id ID` and the agent, then:

```sh
vendetta schedule enable --id ID --acknowledge-uncertain
```

### A schedule never ran

- The scheduler is not running: `vendetta schedule status`.
- Cron times are UTC unless the schedule has `--timezone`.
- Cron minutes missed while the scheduler was down are not caught up. A one-time schedule missed that way runs once when it returns.

## Sandboxes and people

### Claude in a sandbox says your login is unavailable

The proxy could not refresh your login. Run `/login` in your own Claude on the host. `vendetta claude-proxy status` shows the login's expiry and each sandbox's state.

### Vendetta says the sandbox image is another commit

The published image does not match your install. Wait and run `vendetta sandbox image refresh`, or build it with `vendetta sandbox image build --local`.

### A sandbox reads unreachable, `protocol mismatch`

It still runs an image whose link this install no longer speaks. `vendetta sandbox update-all --wait` moves it to the current image. See [Updates](/running/sandboxes/#updates).

### A socket path is too long

Unix socket paths hold at most 107 bytes, 103 on macOS. Keep `XDG_STATE_HOME` short.

### A person's name on the tailnet does not answer

A name works only once a tailnet admin has defined its Service and approved this machine as its host, and only on a tagged machine. `vendetta people list` says what each name waits for; the port address works meanwhile. See [Plugins](/running/plugins/#tailscale).

### Sandboxes are gone after a reboot with Podman

Podman restarts them only with linger and `podman-restart.service`: `loginctl enable-linger` and `systemctl --user enable podman-restart.service`.
The unit starts only containers whose restart policy is `always`: a sandbox made with another needs
`vendetta sandbox recreate NAME --stop` once (`podman inspect --format '{{.HostConfig.RestartPolicy.Name}}' CONTAINER` shows it).
