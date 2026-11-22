---
title: Run at login
description: Keep the worker and the scheduler running from login, on Linux with systemd and on macOS with launchd.
---

How to have Vendetta's two long-running processes start by themselves, for whoever administers the computer. The :term[worker] (`vendetta notify`) is what the chooser, the apps, and every plugin talk to. The :term[scheduler] (`vendetta schedule`) runs schedules.

| | Linux | macOS |
| --- | --- | --- |
| Scheduler | `install.sh` enables `vendetta-schedule.service`, a systemd user unit | `install.sh` loads `dev.vendetta.schedule` |
| Worker | You enable a unit, below | `install.sh` loads `dev.vendetta.notify` |

## Linux: the worker as a systemd user unit

The checkout ships the unit. Copy it, stop a worker you started by hand so the unit can own it, and enable it:

```sh
mkdir -p ~/.config/systemd/user
cp integrations/vendetta-notify.service ~/.config/systemd/user/
vendetta notify stop
systemctl --user daemon-reload
systemctl --user enable --now vendetta-notify.service
```

The unit runs `vendetta notify run` with `Restart=always` and `RestartSec=5`, and `KillMode=process`, so agents and tmux servers outlive a worker restart.

### Give it your PATH

The worker finds provider executables (`claude`, `codex`, `omp`, …) through `PATH`, and a user unit does not have your shell's. Add it with a drop-in:

```sh
systemctl --user edit vendetta-notify.service
```

```ini
[Service]
Environment="PATH=/home/you/.local/bin:/usr/local/bin:/usr/bin"
```

The scheduler's unit gets the installer's `PATH` when `install.sh` first writes it; an existing unit is kept as it is.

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
Desktop notifications need the worker to reach your session's D-Bus. If you use `[notifications] desktop = true`, start the worker from your graphical session.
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

To stop one until the next login or install:

```sh
launchctl bootout gui/$(id -u)/dev.vendetta.notify
```

## Project machines after a reboot

| Runtime | After a reboot |
| --- | --- |
| Docker | dockerd restarts the machines |
| Podman | Restarted only with linger and `systemctl --user enable podman-restart.service`, which `vendetta machine project add` enables for you |

## Check it

```sh
vendetta notify status
vendetta schedule status
```
