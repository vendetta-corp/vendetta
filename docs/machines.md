# Project machines

A project can run its agents in a **machine**: one container per project, on a private
clone of the project, never your checkout. Everything Muxscope does with an agent works
for a machine's agents too: the chooser, the CLI, schedules, Telegram, Discord, and the
apps. Projects stay local unless you list them.

Inside, Claude Code runs with `bypassPermissions`: it never asks for approval, and the
container is the boundary. It is logged in with your subscription through `/login` inside
the machine; the token stays in that machine's volume, where every agent of that machine
can read it.

## Set up

```toml
# ~/.config/muxscope/config.toml
[machines]
runtime = "docker"          # or "podman"
memory = "2g"

[machines.projects.groceries]
repo = "~/projects/groceries"
```

```sh
muxscope machine image build      # once, and after each Muxscope update
muxscope machine create groceries # clone, volumes, container
muxscope machine login groceries  # runs claude inside: type /login
```

Then start agents in `groceries` as usual. Each one runs inside the machine. The
project's `Agents` window gets one pane attached to the machine's own tmux, and selecting
an agent shows it there.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `[machines] runtime` | `"docker"` | `docker` (rootful) or `podman` (rootless). |
| `[machines] runtime_path` | found on `PATH` | The runtime's CLI. |
| `[machines] image` | `"muxscope-machine"` | Image name; builds are tagged with the Muxscope version. |
| `[machines] memory` | `"2g"` | Each machine's memory limit. A machine is never unlimited. Each idle Claude takes about 200 MiB. |
| `[machines] prefix` | `"muxscope-"` | Prefix of container and volume names. |
| `[machines.projects.NAME] repo` | required | Your checkout. It is cloned once and never mounted. |
| `[machines.projects.NAME] memory` | `[machines] memory` | This machine's limit. |

`NAME` is the host project (its git root's name) and the machine's name: `a-z 0-9 _ . -`,
starting with a letter or digit, at most 63. The Master's project cannot be a machine.
Removing a project from the config leaves its container as it is; Muxscope stops listing
its agents.

## Commands

| Command | Does |
|---|---|
| `muxscope machine image build [--claude VERSION]` | Builds the image with this install's Muxscope. |
| `muxscope machine create NAME` | Clones the repo, creates the volumes, and starts the container. |
| `muxscope machine start NAME` / `stop NAME` | Stopping ends every agent; they show as exited and resume later. |
| `muxscope machine recreate NAME [--stop]` | Moves a stopped machine onto the current image, keeping its login, history, and clone. |
| `muxscope machine remove NAME [--purge [--force]]` | Removes the container. `--purge` also deletes its volumes (login, transcripts, history) and the clone; branches not yet fetched need `--force`. |
| `muxscope machine status [NAME] [--json]` | State, image, memory, link, agents, and unfetched branches. |
| `muxscope machine login NAME` | Runs `claude` inside, for `/login`. |
| `muxscope machine fetch NAME` | Brings the machine's branches into your repo as `refs/remotes/machine/*`. |
| `muxscope machine update NAME [REF]` | Sends your `REF` (default: your current branch) into the machine. |
| `muxscope machine shell NAME` | A shell in the clone. |

## Branches

Agents commit on the clone, at
`~/.local/state/muxscope/machines/NAME/NAME`. `fetch` copies its branches into your
repo under `refs/remotes/machine/`, without tags. `update` hands the machine a bundle of
your branch, and the machine fetches it from there.

**The clone belongs to the container.** Anything that runs git in it, or reads its
config, can run what the container put there (`core.fsmonitor`, hooks). Muxscope only
fetches from it and never runs anything inside it. Do not `cd` into it on the host: a
shell prompt that shows git status is enough.

## The image

Debian, tmux, git, a pinned Claude Code with its autoupdater off, and Muxscope's worker
and tmux host, all root's in `/usr/local/bin`. The worker runs inside with the Claude Mod.
There is no sudo, so agents cannot become root inside.

**There is no boundary inside a machine.** Every agent there runs as the same user, in
bypass mode, with the login token readable: any one of them can act as any other, and as
the machine's worker. The boundary is the container's edge. The host treats everything a
machine says as untrusted, names only that machine's agents with its keys, and never opens
a path of the machine's. The container gets the clone, two volumes (Claude's config and
Muxscope's state), and nothing else of the host: no Docker socket, no runtime directory,
no published ports. Its network reaches the internet.

## Docker or Podman

| | Docker | Podman |
|---|---|---|
| For | your own instance | another Linux user's instance, such as a second person's |
| Files in the clone | yours (the image's user is your uid) | that user's (`--userns=keep-id`) |
| Who controls machines | the `docker` group, which is root-equivalent | that user alone |
| After a crash | restarted | restarted |
| After a reboot | restarted by dockerd | restarted only with linger and `systemctl --user enable podman-restart.service` |
| Memory limit | always | needs the memory controller delegated to the user (systemd's default) |
| Runtime state | dockerd's | under `/run/user/UID`, whatever `XDG_RUNTIME_DIR` says |

A second person's instance uses Podman and is never in the `docker` group, so it cannot
reach your machines.

## What differs from local agents

- **Teams stay on one side.** A manager inside a machine leads members in that machine. A
  host manager cannot have machine members, nor the other way.
- No Master, no session profiles, and only providers the image has (Claude).
- No terminal placement: machine agents always run in the machine's tmux.
- The chooser's preview is read-only; Enter opens the agent. Machine agents and projects carry
  a machine badge, and a stopped or unreachable machine's agents show that state, dimmed.
- A schedule in a machine project starts a new agent each run; reusing schedules stay on
  the host.
- An agent's `muxscope alert` and `muxscope timer` stay inside its machine, the board
  (`canvas`) shows the host's agents only, and `[auto_delete]` deletes the host's
  conversations only.
- Telegram, Discord, and the apps send a machine agent photos and text, not documents.
  A page its reply links is copied from the machine as `NAME--page`.
- A stopped machine's conversations show as exited. Resuming one, or starting an agent in
  the project, starts the machine.
- When its link is down, its agents keep their last state, marked unreachable, and refuse
  input until it is back. Nothing is queued or repeated.
