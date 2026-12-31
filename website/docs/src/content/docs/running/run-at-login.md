---
title: Run at login
description: Keep the worker and the scheduler running from login, on Linux with systemd and on macOS with launchd.
---

How to have Vendetta's two long-running processes start by themselves. The :term[worker] (`vendetta notify`) is what the chooser, the apps, and every plugin talk to. The :term[scheduler] (`vendetta schedule`) runs schedules.

| | Linux | macOS |
| --- | --- | --- |
| Scheduler | `install.sh` enables `vendetta-schedule.service`, a systemd user unit | `install.sh` loads `dev.vendetta.schedule` |
| Worker | You enable a unit, below | `install.sh` loads `dev.vendetta.notify` |

## Linux: the worker as a systemd user unit

`install.sh` places `vendetta-notify.service` in `~/.config/systemd/user` with the `PATH` you ran it with, but does not enable it. Stop a worker you started by hand so the unit can own it, then enable it:

```sh
vendetta notify stop
systemctl --user enable --now vendetta-notify.service
```

The unit runs `vendetta notify run` with `Restart=always` and `RestartSec=5`, and `KillMode=process`, so agents, tmux servers and their panes go on when the worker restarts or stops.

The worker finds provider executables (`claude`, `codex`, `omp`, …) through that `PATH`. An existing unit is kept as it is, so after your `PATH` changes, set it in a drop-in:

```sh
systemctl --user edit vendetta-notify.service
```

```ini
[Service]
Environment="PATH=/home/you/.local/bin:/usr/local/bin:/usr/bin"
```

### Stop and restart through systemd

```sh
systemctl --user restart vendetta-notify.service
systemctl --user stop vendetta-notify.service
journalctl --user -u vendetta-notify.service
```

`vendetta notify stop` alone is not enough here: the unit starts the worker again. Under a service manager the worker logs to the journal instead of `worker.log`.

### Keep it running when you log out

```sh
loginctl enable-linger
```

With linger, your user manager starts at boot and stays after you log out, and the worker and scheduler with it. People's Vendettas need this too.

:::note
Desktop notifications need the worker to reach your session's D-Bus. If you use `[plugins.desktop-alerts]`, start the worker from your graphical session.
:::

### Without systemd

`install.sh` says so when it finds no systemd user manager. Start both yourself, from your session's startup:

```sh
vendetta notify start
vendetta schedule start
```

Both are detached, and a repeated start is harmless.

## macOS: launchd

`install.sh` writes two launch agents to `~/Library/LaunchAgents` and loads them:

| Label | Runs |
| --- | --- |
| `dev.vendetta.notify` | `vendetta notify run` |
| `dev.vendetta.schedule` | `vendetta schedule run` |

Each starts at login, is kept alive, and carries the `PATH` you ran `install.sh` with. Rerun `install.sh` after changing your `PATH` or installing a provider somewhere new.

Their logs are files only you can read ([where they are](/running/troubleshooting/)):

```sh
tail -f ~/.local/state/vendetta/notifications/worker.log
```

To stop one until the next login or install:

```sh
launchctl bootout gui/$(id -u)/dev.vendetta.notify
```

## Other units

`install.sh` also places these, off until the command that needs them turns them on:

| Unit | Turned on by |
| --- | --- |
| `vendetta-coordinator.service`, on macOS `dev.vendetta.coordinator` | `vendetta coordinator setup`. See [Coordinator](/running/coordinator/). |
| `vendetta-web.service`, on macOS `dev.vendetta.web` | `vendetta web setup`, which places it. See [Web client](/using/apps/#web-app). |
| `dev.vendetta.auth-broker`, macOS only | The omp Master's launcher. See [Master](/using/master/). |

Each person you add runs under your user manager as `vendetta-person-schedule@NAME` and `vendetta-person-notify@NAME`; `vendetta people add` enables them. See [People](/running/people/).

## Sandboxes after a reboot

| Runtime | After a reboot |
| --- | --- |
| Docker | dockerd restarts the sandboxes |
| Podman | Restarted only with linger and `systemctl --user enable podman-restart.service`, which `vendetta sandbox project add` enables for you |

## Check it

```sh
vendetta notify status
vendetta schedule status
```
