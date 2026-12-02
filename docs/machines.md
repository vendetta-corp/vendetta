# Project machines

A project can run its agents in a **machine**: one container per project, on a private
clone of the project, never your checkout. Everything Vendetta does with an agent works
for a machine's agents too: the chooser, the CLI, schedules, Telegram, Discord, and the
apps. Projects stay local unless you list them. A machine runs on this computer or on a
[box](#on-another-computer), another computer your worker reaches over SSH; it is one of
its project's [places](projects.md#where-agents-run).

Inside, Claude Code runs with `bypassPermissions`: it never asks for approval, whatever
your `[harnesses]` say for agents on this computer, and the container is the boundary. It uses your Claude login through the [Claude
proxy](#your-claude-login), and git to your git hosts uses your [git
login](#your-git-login): no token is ever inside the machine.

## Set up

```toml
# ~/.config/vendetta/config.toml
[machines]
runtime = "docker"          # or "podman"
memory = "2g"
```

```toml
[plugins.claude-proxy]      # your Claude login for every machine, without a copy
```

```sh
vendetta machine project add --existing ~/projects/groceries  # or --new NAME, --clone URL
```

`project add` gets the [image](#the-image) when it is missing or older than this install, clones the
project into the machine's folder, creates its volumes and container, and starts it. The
apps do the same from a project's settings ("Run in a container") and "New container
project". Then start agents in `groceries` as usual. Each one runs inside the machine.
The project's `Agents` window gets one pane attached to the machine's own tmux, and
selecting an agent shows it there.

## Container projects

Which projects run in a machine is the worker's list, `machines/projects.json` in the
state directory, changed only through `vendetta machine project` and the apps:

| Command | Does |
|---|---|
| `vendetta machine project add --existing DIR` | DIR's git repository. A folder that is not one is refused unless `--make-git`, which runs `git init` and commits what is there. |
| `vendetta machine project add --new NAME` | An empty repository with one commit in `[machines] checkouts`/NAME. |
| `vendetta machine project add --clone URL [NAME]` | `git clone URL` there, with your git credentials. |
| `vendetta machine project remove NAME [--delete-folder]` | Lists what goes, then removes the container, its volumes, and its clone, and the project's folder when Vendetta made it (`--new` or `--clone`); a folder you brought (`--existing`) stays unless `--delete-folder`. Before you confirm it warns, plainly, of work that would be lost: uncommitted changes and commits on no remote in a folder that goes, and the machine's uncommitted changes and unfetched branches. Shares of it end first. From the apps, its conversations, each listed, go too, with their chats and topics. |
| `vendetta machine project set NAME --tags a,b` | Its machine's tags, replacing what it had (`""` for none). |
| `vendetta machine project list` | The container projects as JSON. |

The admin adds `--person PERSON` to these and to `start`, `stop`, `recreate`, `fetch`, and
`update`: that person's Vendetta does it as them, and the steps show here.

Each step checks before it acts (`config`, `image`, `clone`, `claude`, `create`,
`restart`, `ready`), so running a command that failed again finishes it. `claude` makes
the machine's [Claude proxy](#your-claude-login) folder, in a person's by asking the
admin's proxy; it fails `claude_unavailable` with the proxy's reason. With Podman, `add` enables
`podman-restart.service` for you, so machines come back after a reboot.

## As a place

Each machine is a [place](projects.md#places) for its project's agents, with its OS and
its tags: its project's (`vendetta machine project set NAME --tags a,b`) and its box's.
A new agent of the project can start there or on this computer, and a project file's `on`
can ask for a machine by name or tag.

## On another computer

A project can run on a **box**: another computer whose Docker or Podman you reach over
SSH. The box needs no Vendetta: your worker drives it through the `provision-ssh`
[provisioner](plugins.md#writing-a-provisioner), and its agents show beside this
computer's. For a computer that runs Vendetta and agents of its own, link it with a
[coordinator](coordinator.md), or [attach](#attach-to-another-vendettas-machine) to one
of its machines. Name each box once, then add projects to it:

```toml
[machines.boxes.lab]
ssh = "me@lab.example"        # an SSH destination, or a Host of ssh_config
runtime = "podman"            # or "docker", on the box
# runtime_path = "/usr/bin/podman"   # on the box; else its PATH's
# ssh_config = "~/.config/vendetta/ssh_config"  # read instead of ~/.ssh/config
```

```sh
vendetta machine project add --existing ~/projects/groceries --box lab
```

In the apps, New container project offers each box as where the project runs. Then
agents start there from the chooser and the apps as on any machine.

A launch or schedule by project can make it there too: with `box`, a project with no
container yet gets one on that box, cloned from its origin, as it starts
(`vendetta schedule add --project ID --place NAME --box lab`).

Everything else works as for a local machine: agents, the chooser (Enter opens an
`ssh -t` pane on the machine's tmux), `start`, `stop`, `recreate`, `fetch`, `update`,
`shell`, `login`, and `remove`. What differs:

- SSH uses your agent, keys, and known hosts. The box's host key must already be known:
  an unknown or changed one is refused, and Vendetta never writes to `~/.ssh`. One master
  connection per box is kept under `$XDG_RUNTIME_DIR/vendetta/ssh`.
- Nothing of this computer is mounted. The image is copied from your runtime to the box's
  when it is missing there (built here, never on the box), with only the layers the box
  does not already have. The clone is a volume on the
  box, made inside from a bundle of your branches. Your instructions and the proxies'
  gitconfigs and shared files are copied in as root, read-only to agents, again whenever
  they change. Claude, git, and your providers' sockets reach it over its link, as on
  this computer: no token or key is ever on the box.
- `fetch` and `update` move branches as bundles over SSH; `fetch` needs the machine
  running. Each connection through the link carries about 5 MB/s at 50 ms.
- On the box, install its runtime and enable its restart yourself if machines should
  come back after it reboots. For rootless Podman on Debian:

  ```sh
  sudo apt install podman uidmap passt fuse-overlayfs dbus-user-session catatonit
  sudo loginctl enable-linger $USER
  systemctl --user enable podman-restart.service   # log in again first if dbus-user-session was new
  ```
- People's machines always run on this computer.

### Attach to another Vendetta's machine

When the box runs its own Vendetta, attach to one of its container projects instead.
Its agents show here and you start, prompt, approve, and open them as any machine's;
the box's Vendetta keeps making, updating, and removing it.

```toml
[machines.boxes.studio]
ssh = "me@studio.example"
vendetta = true
# vendetta_path = "/home/me/.local/bin/vendetta"   # on the box; else its PATH's
```

```sh
vendetta machine attach studio groceries   # the box's container project
vendetta machine detach groceries          # forget it here; it keeps running there
```

- Each call runs `vendetta machine …` on the box over SSH, so the box needs a
  Vendetta with `machine attach` support. SSH works as for any box.
- Its Claude, git, and providers are the box's, served by the box's own link: nothing
  of this computer's reaches it.
- `start` and `stop` are passed to the box's Vendetta. `create`, `recreate`, `remove`,
  `fetch`, `update`, `login`, and `project remove` are refused: run them on the box.
  `update-all` leaves it alone.
- Its project files, schedules, and sharing are the box's. Attaching is CLI only; the
  apps list its agents.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `[machines] runtime` | `"docker"` | `docker` (rootful) or `podman` (rootless): the [provisioner](plugins.md#writing-a-provisioner) `vendetta-provision-NAME` that makes machines. |
| `[machines] runtime_path` | found on `PATH` | The runtime's CLI, which the provisioner runs. |
| `[machines.boxes.NAME]` | none | A [box](#on-another-computer): `ssh`, `runtime`, `runtime_path`, `ssh_config`, and `tags`, its machines' tags; `vendetta = true` (and `vendetta_path`) for one whose own Vendetta's machines are [attached to](#attach-to-another-vendettas-machine). |
| `[worker] tags` | `[]` | This computer's tags, as a place agents run. |
| `[machines] image` | `"vendetta-machine"` | Local image name; builds are tagged with the Vendetta version, pulls with the commit. |
| `[machines] registry` | `"registry.example.com/gngeorgiev/vendetta-machine"` | Where CI publishes the image as `:latest`. `""` builds it locally. |
| `[machines] memory` | `"2g"` | Each machine's memory limit. A machine is never unlimited. Each idle Claude takes about 200 MiB. |
| `[machines] prefix` | `"vendetta-"` | Prefix of container and volume names. |
| `[machines] claude_proxy` | `"socket"` | How Claude reaches the Claude proxy: `socket`, or `token` for a Claude version whose socket mode broke. |
| `[machines] checkouts` | `"~/projects"` | Where new and cloned container projects are made. |
| `[machines] instructions` | `""` | Instructions every agent in your container projects and people's follows, as Claude's managed `CLAUDE.md` (read-only at `/etc/claude-code`). A change reaches each machine's next session, people's after `vendetta people update`. A machine made before this setting existed needs `recreate` once. A person's Master gets none. |

A name is typed as you like: capitals, spaces, and other characters fold into the
machine's name, `a-z 0-9 _ . -`, lowercase, with one `-` for each run of anything else,
trimmed, at most 63 (`Test 626` becomes `test-626`). A new or cloned project's folder takes
the folded name, so folder and machine match; an existing folder keeps its own name
(`~/projects/MyApp` runs as `myapp`). Refused only when nothing usable is left, when it
folds to one of Vendetta's own names or `chats`, or when another container
project already has it, which the refusal names.

## Commands

| Command | Does |
|---|---|
| `vendetta machine image build` | Gets [this install's image](#the-image). |
| `vendetta machine image build --local [--claude VERSION]` | Builds it here with this install's Vendetta. |
| `vendetta machine update-all [--wait]` | [Moves every machine onto this install's image](#updates): what the worker does by itself after an install. |
| `vendetta machine image refresh` | Gets it again when this install's differs from the last one (keeping a pinned Claude), and recreates stopped machines onto it; running ones are named, never stopped. |
| `vendetta machine create NAME` | For a listed project: clones the repo, creates the volumes, and starts the container. |
| `vendetta machine start NAME` / `stop NAME` | Stopping ends every agent; they show as exited and resume later. |
| `vendetta machine recreate NAME [--stop]` | Moves a stopped machine onto the current image, keeping its login, history, and clone. |
| `vendetta machine remove NAME [--purge [--force]]` | Removes the container. `--purge` also deletes its volumes (login, transcripts, history) and the clone; branches not yet fetched need `--force`. |
| `vendetta machine status [NAME] [--json]` | State (as your worker reads it while it runs, with why a machine cannot be reached), image (current only when it is what this install builds), memory, link, agents, and unfetched branches. |
| `vendetta machine login NAME` | Runs `claude` inside, for `/login`: only for a project that does not have your Claude ([sharing](people.md#sharing)). |
| `vendetta machine fetch NAME` | Brings the machine's branches into your repo as `refs/remotes/machine/*`. |
| `vendetta machine update NAME [REF]` | Sends your `REF` (default: your current branch) into the machine. |
| `vendetta machine shell NAME` | A shell in the clone. |

## The image

CI builds the image from each push to `main` that changes what it is built from and
publishes one tag, `[machines] registry`:latest, labeled with its commit and a hash of
those sources (`integrations/machine/sources.sh`). An install pulls it and uses it only
when the hash is its own, which `install.sh` records from a clean checkout. Otherwise it
says which commit `:latest` is and stops: wait for CI and run
`vendetta machine image refresh`, or build it here with `vendetta machine image build
--local`, which an install of an unpushed commit or uncommitted changes, or a change to
`integrations/machine/`, needs.

These always build locally: token mode, a pinned `--claude`, Docker as a user other
than 1000, and `registry = ""`.

## Updates

After an install, the worker moves every machine onto the new image by itself, a minute
after it starts and every 15 minutes while one is behind. `vendetta machine update-all`
starts the same job now; `--wait` waits for it to end. The job:

- gets this install's image, as `image build` does (keeping a pinned Claude);
- recreates each stopped machine at once, and each running one when none of its agents
  is working, asking for approval, or waiting on its question, one at a time, then
  resumes the conversations that were open in it. Volumes and the clone are kept. One
  still busy after 100 minutes waits for the next run;
- then removes the machine images nothing uses: here, all but the current one (and
  people's); on each box, all but the one copied last.

While a machine is recreated, the apps and the chooser show it as updating, and sends to
it are refused until it runs. A box gets only the layers it does not have.

A machine still on an image whose link this install no longer speaks reads unreachable,
`protocol mismatch` in `vendetta machine status`, until `update-all` moves it; meanwhile
your worker tries it again every 30 seconds.

## Your Claude login

The `claude-proxy` plugin serves your Claude login to every machine without copying it.
Each machine gets its own Unix socket (in `~/.local/state/vendetta/machines/NAME/claude`),
which the machine's link to your worker serves inside at `/run/vendetta-link/claude/claude.sock`:
each connection is carried over the link, so a machine on another box reaches it the same
way. What you share with it is mounted at `/run/vendetta-claude`. Claude inside runs its native socket
mode (`ANTHROPIC_UNIX_SOCKET`, with `CLAUDE_CODE_OAUTH_TOKEN=ssh-placeholder` and
`CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`, set in the image), sends no credential, and
contacts nothing else. The proxy adds your current token and forwards only Claude's model
requests (`/v1/messages`, `count_tokens`, `/v1/models`, and your account's policy) to
Anthropic, streamed. Everything else is refused.

- Agents in a machine use your plan's limits, and the proxy counts what each machine
  used, but they never see your token.
- Only Claude refreshes your login. When it is about to expire and no Claude of yours is
  running, the proxy runs your `claude auth status`, which refreshes it. If that fails,
  machines' Claude says your login is unavailable: run `/login` in your own Claude.
- `vendetta claude-proxy status` shows the login's expiry and each machine's state, last
  use, requests, tokens, and whose login it takes (this worker's or, joined, the
  [coordinator's](coordinator.md#where-each-claude-login-comes-from)). The apps show the
  same in Settings, Claude Login.
- A machine made before the proxy keeps its old `/login` until you run
  `vendetta machine recreate NAME --stop`, which also deletes that copy.
- `machine image build` checks that the image's Claude still works with the proxy: its
  Claude, with no network, must answer through a stand-in socket. If a Claude version
  breaks socket mode, the build fails and says so. Build with an older `--claude`, or set
  `[machines] claude_proxy = "token"`, where Claude sends a fixed dummy token to a
  forwarder inside the machine, which relays it to the same socket. In token mode
  Claude does not fetch your account's policy.
- Unix socket paths are at most 107 bytes: keep `XDG_STATE_HOME` short.

## Your git login

Git to github.com uses your own GitHub when you connect it ([plugins](plugins.md#github)):
the machine's `/run/vendetta-providers` holds your providers' `gitconfig`, which the
image's `/etc/gitconfig` includes, and the link serves their sockets at
`/run/vendetta-link/providers`; the token stays on the host.

With `[plugins.git-proxy]` (see [plugins](plugins.md#git-proxy)), the `git-proxy`
plugin serves your git login for the hosts it lists. Each machine gets `git.sock` and a
`gitconfig` in its own folder (`~/.local/state/vendetta/machines/NAME/git`). The
`gitconfig` is mounted at `/run/vendetta-git`, which the image's `/etc/gitconfig`
includes; the link serves `git.sock` at `/run/vendetta-link/git/git.sock`. It rewrites each host's
`https://HOST/`, `ssh://git@HOST/`, and `git@HOST:` remotes to `http://vendetta-git/HOST/`,
reached through `git.sock` as a SOCKS proxy. The proxy adds your token and forwards only
git's clone, fetch, and push (smart HTTP) to `https://HOST`. Everything else is refused,
Git LFS included.

- Agents in a machine clone, fetch, and push every repo your login can, as you. A host with
  `push = false` takes clones and fetches only.
- A machine made with the git login has its clone's `origin` set to your repo's own
  remote when that remote is on one of the hosts, so agents can `git push origin`. An older
  machine's `origin` stays your repo's path.
- `vendetta git-proxy status` counts each machine's git requests and refusals.
- Without the plugin, git in a machine has no login for those hosts. It needs no Claude
  proxy, nor the Claude proxy it.
- A machine made before the git proxy had its own plugin gets `/run/vendetta-git` with
  `vendetta machine image build` (or `refresh`) and `vendetta machine recreate NAME`.

## Skills and MCP servers

Each start writes the `vendetta`, `vendetta-pages`, and `vendetta-alerts` skills at the
machine's Vendetta version into its `~/.claude/skills`, so a recreate onto a new image brings
them up to date. A skill of one of those names that an agent wrote itself stays.

A machine's Claude loads the plugin of the skills and MCP tools on its project's
[Sharing list](people.md#sharing), from `/run/vendetta-claude/shared`
([plugins](plugins.md#skills-and-mcp-tools-you-share)): one MCP server, `vendetta`, lists
the tools picked for it, and their servers run on the host, never inside. A machine's own
skill or server of the same name wins: the shared one is left out of that machine. A machine made before this gets it at `recreate`.

What agents add themselves stays when the machine is recreated: `claude mcp add`
(user and local scope), `~/.claude/skills`, and installed plugins live in the Claude
volume, and `~/.local/share` is a volume of its own (`NAME-tools`), where uv, pipx, and
npm put the tools their servers need. `~/.gitconfig` (git's global config, such as
`user.name`) and `~/projects` (other repositories agents clone) link into that volume.
`remove --purge` deletes all three.

## Branches

Commits in a machine are yours by default: its git gets your `user.name` and `user.email`
from this computer's git config each time it starts (a person's machines get none). An
agent's own `git config` wins.

Agents commit on the clone, at
`~/.local/state/vendetta/machines/NAME/NAME`. `fetch` copies its branches into your
repo under `refs/remotes/machine/`, without tags. `update` hands the machine a bundle of
your branch, and the machine fetches it from there.

**The clone belongs to the container.** Anything that runs git in it, or reads its
config, can run what the container put there (`core.fsmonitor`, hooks). Vendetta only
fetches from it and never runs anything inside it. Do not `cd` into it on the host: a
shell prompt that shows git status is enough.

## Inside the image

Debian, tmux, git, a pinned Claude Code with its autoupdater off, and Vendetta's worker
and tmux host, all root's in `/usr/local/bin`. The worker runs inside with the Claude Mod.
There is no sudo, so agents cannot become root inside.

It also holds what Playwright's `install-deps chromium` installs on Debian 13 (Chromium's
libraries, Xvfb, fonts), Noto and DejaVu fonts for Cyrillic text, `xz-utils`, and `unzip`.
Node and browsers are not in it: agents install them under `~/.local/share`, which stays
across recreate. `PLAYWRIGHT_BROWSERS_PATH` points Playwright's browsers there.

**There is no boundary inside a machine.** Every agent there runs as the same user, in
bypass mode: any one of them can act as any other, and as the machine's worker, and use
your Claude limits through the proxy's socket. The boundary is the container's edge. The host treats everything a
machine says as untrusted, names only that machine's agents with its keys, and never opens
a path of the machine's. The container gets the clone, three volumes (Claude's config,
Vendetta's state, and installed tools), its Claude proxy socket, and nothing else of the host: no Docker
socket, no runtime directory, no published ports. Its network reaches the internet.

## Docker or Podman

| | Docker | Podman |
|---|---|---|
| For | your own machines | yours, and [people](people.md)'s, which run only in Podman |
| Files in the clone | yours (the image's user is your uid) | yours (`--userns=keep-id`) |
| On a box | the box's Docker | the box's rootless Podman, in its own user mapping: nothing is mounted, so no re-owned copy of the image per machine |
| Who controls machines | the `docker` group, which is root-equivalent | you alone |
| After a crash | restarted | restarted |
| After a reboot | restarted by dockerd, unless you stopped it | restarted only with linger and `systemctl --user enable podman-restart.service`, stopped ones too |
| Memory limit | always | needs the memory controller delegated to the user (systemd's default) |
| Runtime state | dockerd's | under `/run/user/UID`, whatever `XDG_RUNTIME_DIR` says |

People's machines run in your rootless Podman, named `vendetta.NAME.PROJECT` and labelled
with the person; each person's Vendetta acts only on its own. `[people]` sets their
machines' memory, CPUs, processes, and how many each may have
([people](people.md#what-add-makes)). A machine sees only its own clone, volumes, and
Claude proxy socket: never another's, a worker's socket, or your files.

## What differs from local agents

- **Teams stay on one side.** A manager inside a machine leads members in that machine. A
  host manager cannot have machine members, nor the other way.
- No Master, no session profiles, and only providers the image has (Claude).
- A [project file](project-file.md#container-projects) in the clone runs its agents and
  teams in the machine, trusted from the host.
- No terminal placement: machine agents always run in the machine's tmux.
- The chooser's preview is read-only; Enter opens the agent. Machine agents and projects carry
  a machine badge, and a stopped or unreachable machine's agents show that state, dimmed.
- The pane that shows a machine's tmux outlives the machine: when it stops, is updated, or
  its box goes away, the pane says so and attaches again once the machine runs, so its
  session and your client stay. `q` closes it.
- A schedule in a machine project starts a new agent in the machine, or with `--reuse`
  prompts the conversation its first run started there, resumed once exited and replaced
  only once the machine no longer has it. An exact `--session-id` is the host's only.
- `vendetta secret` works inside a machine: its worker hands the call to the host, which
  asks you for approval there as for any agent (the card names the machine), and values
  come back only into the command `exec` runs inside. No vault or provider runs in a
  machine. See [secrets](secrets.md).
- An agent's `vendetta alert` and `vendetta timer` stay inside its machine, and `[auto_delete]` deletes the host's
  conversations only.
- `vendetta diff` works inside a machine: its worker hands the command to the host's
  [changes](changes.md) plugin, which follows the clone's branches by fetching from it. A
  change's Uncommitted view does not read a machine's work tree.
- `vendetta apps` works inside a machine through the host's [apps](marketplace.md) plugin:
  an app's page and state live in your pages folder, and the agent reads and writes the
  state with `vendetta apps state`. `vendetta apps add` takes an app only from inside the
  machine's clone.
- Telegram, Discord, and the apps send a machine agent photos and text, not documents.
  A page its reply links is copied from the machine as `NAME--page`.
- A stopped machine's conversations show as exited. Resuming one, or starting an agent in
  the project, starts the machine.
- When its link is down, its agents keep their last state, marked unreachable, and refuse
  input until it is back. Nothing is queued or repeated. Its Claude and git reach your
  proxies only through the link: requests in flight when it drops fail, and Claude and git
  retry as they would on any network error.
