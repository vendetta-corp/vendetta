# Instances

An instance is a full Muxscope for another person on this machine: their own Linux
user, worker, Master, schedules, app/web endpoint, paired devices, and Claude login.
They are its owner; it never sees your agents, and yours never see theirs.

```sh
muxscope instance add ana          # their user, install, worker, tailnet port, pairing code
muxscope instance login ana        # their Claude Code, to /login with their own account
muxscope instance pair ana         # a new pairing code for their app or browser
muxscope instance list             # each instance's port, worker, and version
muxscope instance update           # after you deploy: your installed version, workers restarted
muxscope instance remove ana       # confirm, then their user, home, and serve port go
```

Run them as yourself. Steps that need root go through `sudo`, each printed before it
runs. `--dry-run` on `add`, `update`, and `remove` prints every step and runs nothing.
Every step checks before it acts, so rerunning a command that failed finishes it;
`list` shows an unfinished one as `incomplete: STEP`.

## What `add` makes

- A Linux user `ana` in its own group only (never `wheel`, `docker`, `kvm`, or
  `libvirt`), no password, home mode 0700, lingering so the worker runs without a login,
  and a subuid/subgid range for rootless Podman.
- Your installed `muxscope`, `muxscope-messaging`, `muxscope-host-tmux`, web client, and
  Claude Code version, copied into their home. Claude runs it as its native install
  and updates itself there.
- A config with the next free app port from 8744 and a `public_url` on your tailnet host
  (from your own `[plugins.messaging.app] public_url`, or `--tailnet-host`), the Master
  (with `--dangerously-skip-permissions`, as yours), the Claude Mod, and the skills.
- `sudo tailscale serve --bg --https=PORT http://127.0.0.1:PORT`, and a pairing code.

Their phone needs tailnet access to this machine: invite them or share the machine.
Messaging bots for them are not set up; they can add their own to their config.
Local users can read each other's `/proc/*/cmdline` unless `/proc` is mounted
`hidepid=2`.

Their scheduler and notify worker (which serves the app endpoint) are
`muxscope-schedule.service` and `muxscope-notify.service` in their user manager.
`update` copies only what changed, refreshes the Mod, skills, and units, keeps their
config, and restarts both workers; their agents keep running. `--claude` also copies your
current Claude Code.

`remove` lists what goes and asks you to type the name (`--confirm NAME` without a
terminal): the serve port, linger, their processes, their files in `/tmp`, their subid
ranges, the user, and the home with their conversations, login, and containers.
`--keep-home` keeps the home as `/home/NAME.removed-DATE`, owned by root.

Only users `add` made are touched; the record is `instances.json` in your state
directory.

Your app and web devices can do all of this too (People, in Settings), so a paired
device of yours can cause `sudo` actions. Revoke a lost device at once:
`muxscope-messaging app devices`, then `muxscope-messaging app revoke ID`.
