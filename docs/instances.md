# Instances

An instance is a full Muxscope for another person on this machine: their own Linux
user, worker, Master, schedules, app/web endpoint, and paired devices. By default they
have what you have: [your Claude, git, and voice](#what-they-take-from-you), through you,
never a copy of your credentials. They are its owner; it never sees your agents, and yours never see
theirs.

```sh
muxscope instance add ana          # their user, install, worker, tailnet port, pairing code
muxscope instance login ana        # their own Claude account instead of yours: /login as them
muxscope instance login ana --admin # back to your login, through the Claude proxy
muxscope instance pair ana         # a new pairing code for their app or browser
muxscope instance list             # each instance's port, worker, and version
muxscope instance update           # after you deploy: your installed version, workers restarted
muxscope instance update ana --voice own # their own voice instead of yours (--voice proxy: yours)
muxscope instance remove ana       # confirm, then their user, home, and serve port go
muxscope instance rename ana "Ana" # what people see them called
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
  and updates itself there. Its first run asks nothing: onboarding is marked done, and
  where their profile uses `--dangerously-skip-permissions` its warning is accepted
  (`skipDangerousModePermissionPrompt`), each only when unset; `update` sets them for
  existing people.
- A config with the next free app port from 8744 and a `public_url` on your tailnet host
  (from your own `[plugins.messaging.app] public_url`, or `--tailnet-host`), the Master
  (with `--dangerously-skip-permissions`, as yours), `[machines] runtime = "podman"`, the Claude
  Mod, and the skills.
- `/var/lib/muxscope-claude/ana`, yours, in their group, mode 2750: where your Claude
  proxy makes their sockets. Their Claude gets the socket mode's variables from
  `~/.config/environment.d/60-muxscope-claude.conf` (Claude reads them only from its
  environment), so their worker, its tmux, and every Claude they start use your login.
  Their own `~/.claude/.credentials.json` is removed. Run `[plugins.claude-proxy]` on your
  side.
- An `include.path` of `/var/lib/muxscope-claude/ana/host/gitconfig` in their git config
  (`~/.gitconfig`, or `~/.config/git/config` when only that exists), once: your [git
  login](#git).
- `sudo tailscale serve --bg --https=PORT http://127.0.0.1:PORT`, and a pairing code.
  With the [Tailscale plugin](plugins.md#tailscale), the plugin serves the port instead,
  and their own name (`muxscope-ana.TAILNET`) beside it, which becomes their address once
  a tailnet admin defines its Service and approves this machine as its host; `list` shows
  what it waits for.

A consumer Claude subscription is for one person: serving another person's Claude from
yours is account sharing under Anthropic's terms. It is your call; `instance login`
gives them their own account instead.

Their phone needs tailnet access to this machine: invite them or share the machine.
Messaging bots for them are not set up; they can add their own to their config.
Local users can read each other's `/proc/*/cmdline` unless `/proc` is mounted
`hidepid=2`.

Their scheduler and notify worker (which serves the app endpoint) are
`muxscope-schedule.service` and `muxscope-notify.service` in their user manager.
`update` copies only what changed, refreshes the Mod, skills, and units, keeps their
config, makes their Claude proxy folder if it is missing (instances made before it need
one `update`), and restarts both workers; their agents keep running. Then, as them, it runs
`muxscope machine image refresh`: their machine image is built again with the new Muxscope and
their stopped machines are recreated onto it. A running machine is never stopped: `instance list`
names it, and their container project says to recreate it. `--claude` also copies your
current Claude Code.

## What they take from you

A person has what you have configured, through you: each capability below is on unless
you turn it off for them, and your credentials never leave your account. A new one joins
this list, on by default too.

| Capability | Flag on `add` and `update` | Through |
|---|---|---|
| Claude | `--claude-login proxy\|own` (or `instance login`) | your [Claude proxy](machines.md#your-claude-login), for them and their machines |
| Git | `--git proxy\|own` | your [git login](#git) for your git hosts, for them and their machines |
| Voice | `--voice proxy\|own` | your [transcription and narration](voice.md#for-people), through your worker |

`proxy` is the default; `own` means they use their own. `update` sets a change up on
their side (their Claude's variables, their git's include, their worker's
`shared.json`) and restarts their worker; it sets it up whenever the registry's choice is
not the one last set up, so the first `update` after you deploy turns new capabilities on
for existing instances. `list` shows each person's ("yours: claude, git, voice; their
own: nothing", and "at the next update" for one not set up yet). The apps' People screen
has a switch per capability for each person, which runs the same update; a capability
you have not configured shows as such, and turns on for them once you do.

## Skills and MCP servers you pick

Unlike the capabilities above, nothing of your skills and MCP servers is shared until you
pick it, one by one, for a person, for everyone (people added later too), or for your own
container projects:

```sh
muxscope instance shared [ana]                    # your skills and servers; ana's picks
muxscope instance pick ana --skill writing-plans  # --mcp NAME for a server; --off to stop
muxscope instance pick --everyone --skill humanizer
muxscope instance pick --machines --mcp gateway   # your own container projects
muxscope instance pick ana --mcp gateway --reload # then reload her sessions, each once idle
muxscope instance reload ana
```

The apps' People screen has a switch for each, with "Share with everyone", and "Reload
their sessions". A shared MCP server runs on your side, as you: they can use it as you can.
Their Claude loads what you pick from a plugin your proxy keeps in their folder
(`instance update` points it there once). Their own skills and servers stay theirs, and
one of the same name wins over yours. See [plugins](plugins.md#skills-and-mcp-servers-you-share).

## Their own accounts

What you share reaches them through you. Their own accounts are the opposite, and theirs
alone: they connect GitHub (and providers like it) themselves, in their Settings →
Connections or `muxscope providers connect github` as them, with the `client_id` `update`
copies from your `[plugins.github]`. Its token stays in their user; you see only whether it
is connected and as whom (People, `instance list`: "connected: GitHub: octocat"), and there is
no flag for it.

## Git

With `[plugins.claude-proxy.git]` on your side ([plugins](plugins.md#claude-proxy)), an
instance's git, and its machines' git, clone, fetch, and push your git hosts' repos with
your login, which never leaves your proxy. They can read every repo your login can and,
unless a host has `push = false`, push to it. Their remotes keep their real URLs: the
included `gitconfig`, which your proxy keeps in their folder, rewrites them at use. Git
skips an include whose file is missing, so without the git table their git works as before.
Their own helpers are never asked for those hosts.

With `--git own`, the include goes and their targets get no `git.sock`, their machines'
included.

`remove` lists what goes and asks you to type the name (`--confirm NAME` without a
terminal): the serve port, linger, their processes, their Claude proxy folder in
`/var/lib/muxscope-claude`, their files in `/tmp`, their subid ranges, the user, and the
home with their conversations and containers.
`--keep-home` keeps the home as `/home/NAME.removed-DATE`, owned by root.

Only users `add` made are touched; the record is `instances.json` in your state
directory.

## From the apps

Your app and web devices can do all of this too (People, in Settings): add a person
with their display name, show a new pairing code (made by their own Muxscope), update one
or all, rename, and remove. Your worker runs the same commands, without a terminal, and
the app shows each step; a failed one shows its output and Retry runs it again from its
checks. `remove` shows its plan first, and goes only while nothing in it changed.

This needs `sudo` without a password (`sudo -n true`). Where sudo asks for one, the app
says so and nothing runs: run `muxscope instance add NAME` in a terminal instead.

A paired device of yours can therefore cause `sudo` actions. Revoke a lost device at
once: `muxscope-messaging app devices`, then `muxscope-messaging app revoke ID`.

People see each other's names only. You also see each person's project names and
machine states, and can start, stop, fetch, recreate, and remove their container
projects, and make new ones in their home: their Muxscope does it as them. You never
see their chats unless they share one.
