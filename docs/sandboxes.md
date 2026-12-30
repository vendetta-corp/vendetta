# Sandboxes

A project can run its agents in a **sandbox**: one container per project, on a private
clone of the project, never your checkout. Everything Vendetta does with an agent works
for a sandbox's agents too: the chooser, the CLI, schedules, Telegram, Discord, and the
apps. Projects stay local unless you list them. A sandbox is a container or a [VM](#in-a-vm), and runs on this host or on
[another host](#on-another-host) your worker reaches over SSH; it is one of its
project's [places](projects.md#where-agents-run).

Inside, Claude Code, omp, Codex, and agy run without asking for approval, whatever your
`[harnesses]` say for agents on this host: the container is the boundary. Claude still asks
before a [removal it finds dangerous](agents.md#launch-arguments), such as `rm -rf "$DIR"/*`;
your setting for that stays on this host too. Claude and omp use
your Claude login through the [Claude proxy](#your-claude-login); Codex and agy use your Codex
and Google logins the same way once the project is granted them, else their own. git to your
git hosts uses your [git login](#your-git-login): no token is ever inside the sandbox.

## Set up

```toml
# ~/.config/vendetta/config.toml
[sandboxes]
runtime = "docker"          # or "podman", "vm", "microvm"
memory = "2g"
```

```toml
[plugins.claude-proxy]      # your Claude login for every sandbox, without a copy
```

```sh
vendetta sandbox project add --existing ~/projects/groceries  # or --new NAME, --clone URL
```

`project add` gets the [image](#the-image) when it is missing or older than this install, clones the
project into the sandbox's folder, creates its volumes and container, and starts it. A project run in a sandbox from its only checkout here keeps its name, colour, and chats,
as the sandbox's project. A project that keeps a checkout elsewhere stays as well, and the sandbox's
project is named apart (`NAME-2`); agents in the sandbox start from that project. Then start agents in `groceries` as usual. Each one runs inside the sandbox.
The project's `Agents` window gets one pane attached to the sandbox's own tmux, and
selecting an agent shows it there.

## Sandbox projects

Which projects run in a sandbox is the worker's list, `sandboxes/projects.json` in the
state directory, changed only through `vendetta sandbox project`:

| Command | Does |
|---|---|
| `vendetta sandbox project add --existing DIR` | DIR's git repository. A folder that is not one is refused unless `--make-git`, which runs `git init` and commits what is there. |
| `vendetta sandbox project add --new NAME` | An empty repository with one commit in `[sandboxes] checkouts`/NAME. |
| `vendetta sandbox project add --clone URL [NAME]` | `git clone URL` there, with your git credentials. `-` for URL reads it from stdin. |
| `vendetta sandbox project remove NAME [--delete-folder]` | Lists what goes, then removes the container, its volumes, and its clone, and the project's folder when Vendetta made it (`--new` or `--clone`); a folder you brought (`--existing`) stays unless `--delete-folder`. [What the history already has of its chats](#its-chats) stays. Before you confirm it warns, plainly, of [work that would be lost](#what-a-removal-would-lose). A running sandbox is stopped, then read again: work that came meanwhile ends the removal, and nothing is deleted. Shares of it end first. |
| `vendetta sandbox project add … --runtime NAME [--cpus N] [--memory 4g] [--disk 30G]` | Runs it in `NAME`'s sandbox, kept for good: `docker`, `podman`, or a [VM](#in-a-vm); `[sandboxes] runtime` when omitted. `--cpus` and `--disk` size a VM. |
| `vendetta sandbox project set NAME --tags a,b` | Its sandbox's tags, replacing what it had (`""` for none). |
| `vendetta sandbox project set NAME [--memory 4g] [--cpus N] [--disk 30G]` | Its size, applied when its sandbox is next recreated; `""` (or `--cpus 0`) goes back to the default. |
| `vendetta sandbox project list` | The sandbox projects as JSON. |

A new project's name has no two dashes together and none at an end, and is not that of
[a person](people.md) here; a folder named so is renamed first.

The admin adds `--person PERSON` to `project add`, `project remove`, `project list`, `start`,
`stop`, `recreate`, `fetch`, and `update`: that person's Vendetta does it as them, and the steps
show here. With a [coordinator](coordinator.md), `--at WORKER` on any of them, `update-all`, and
`runtimes` does it on another of your workers; `--existing DIR` and `--host` are that worker's.

Each step checks before it acts (`config`, `image`, `clone`, `claude`, `create`,
`restart`, `ready`), so running a command that failed again finishes it, with the sizes
given then; another `--host` or `--runtime` is taken while nothing of it is made yet.
`claude` makes
the sandbox's [Claude proxy](#your-claude-login) folder, in a person's by asking the
admin's proxy; it fails `claude_unavailable` with the proxy's reason. With Podman, `add` enables
`podman-restart.service` for you, so sandboxes come back after a reboot (Podman 5 and later).

## As a place

Each sandbox is a [place](projects.md#places) for its project's agents, with its OS and
its tags: its project's (`vendetta sandbox project set NAME --tags a,b`) and its host's.
A sandbox project is its own project, listed under the sandbox's name, even when a
checkout on this host has the same remote: their agents, chats, and settings stay apart.
A project file's `on` can ask for a sandbox by name or tag.

## On another host

A project's sandbox can run on an **SSH host**: another host whose Docker or Podman you
reach over SSH. It needs no Vendetta: your worker drives it through the `provision-ssh`
[provisioner](plugin-authoring.md#writing-a-provisioner), and its agents show beside this
host's. For a host that runs Vendetta and agents of its own, link it with a
[coordinator](coordinator.md), or [attach](#attach-to-another-vendettas-sandbox) to one
of its sandboxes. Name each host once, then add projects to it:

```toml
[hosts.lab]
ssh = "me@lab.example"        # an SSH destination, or a Host of ssh_config
runtime = "podman"            # or "docker", on the host
# runtime_path = "/usr/bin/podman"   # on the host; else its PATH's
# ssh_config = "~/.config/vendetta/ssh_config"  # read instead of ~/.ssh/config
```

```sh
vendetta sandbox project add --existing ~/projects/groceries --host lab
```

Agents then start there from the chooser and the apps as in any sandbox.

A launch or schedule by project can make it there too: with `host`, a project with no
sandbox yet gets one on that host, cloned from its origin, as it starts
(`vendetta schedule add --project ID --place NAME --host lab`).

Everything else works as for a sandbox on this host: agents, the chooser (Enter opens an
`ssh -t` pane on the sandbox's tmux), `start`, `stop`, `recreate`, `fetch`, `update`,
`shell`, `login`, and `remove`. What differs:

- SSH uses your agent, keys, and known hosts. The host's SSH key must already be known:
  an unknown or changed one is refused, and Vendetta never writes to `~/.ssh`. One master
  connection per host is kept under `$XDG_RUNTIME_DIR/vendetta/ssh`.
- Nothing of this host is mounted. The image is copied from your runtime to the SSH host's
  when it is missing there (built here, never there), with only the layers it
  does not already have. The clone is a volume on the
  SSH host, made inside from a bundle of your branches, once: a clone already there is
  never made again. A shallow repository needs `git fetch --unshallow` first. Your
  instructions and the proxies' gitconfigs and shared files are copied in as root,
  read-only to agents, again whenever they change. Claude, git, and your providers' sockets
  reach it over its link, as on this host: no token or key is ever on the SSH host.
- `fetch` and `update` move branches as bundles over SSH; `fetch` needs the sandbox
  running.
- On the SSH host, install its runtime and enable its restart yourself if sandboxes should
  come back after it reboots. For rootless Podman on Debian:

  ```sh
  sudo apt install podman uidmap passt fuse-overlayfs dbus-user-session catatonit
  sudo loginctl enable-linger $USER
  systemctl --user enable podman-restart.service   # log in again first if dbus-user-session was new
  ```
- People's sandboxes always run on this host.

### Attach to another Vendetta's sandbox

When the host runs its own Vendetta, attach to one of its sandbox projects instead.
Its agents show here and you start, prompt, approve, and open them as any sandbox's;
the host's Vendetta keeps making, updating, and removing it.

```toml
[hosts.studio]
ssh = "me@studio.example"
vendetta = true
# vendetta_path = "/home/me/.local/bin/vendetta"   # on the host; else its PATH's
```

```sh
vendetta sandbox attach studio groceries   # the host's sandbox project
vendetta sandbox detach groceries          # forget it here; it keeps running there
```

- Each call runs `vendetta sandbox …` on the host over SSH, so the host needs a
  Vendetta with `sandbox attach` support. SSH works as for any SSH host.
- Its Claude, git, and providers are the host's, served by the host's own link: nothing
  of this host's reaches it.
- `start` and `stop` are passed to the host's Vendetta. `create`, `recreate`, `remove`,
  `fetch`, `update`, `login`, and `project remove` are refused: run them on that host.
  `update-all` leaves it alone.
- Its project files, schedules, and sharing are the host's. Attaching is CLI only; the
  apps list its agents.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `[sandboxes] runtime` | `"docker"` | New projects' runtime: `docker` (rootful), `podman` (rootless), `vm`, or `microvm` ([VMs](#in-a-vm)), the [provisioner](plugin-authoring.md#writing-a-provisioner) `vendetta-provision-NAME` that makes sandboxes; `none` runs none (a [micro VM host](hosts.md)'s). A project keeps the one it was added with. |
| `[vms]` | | Both VM kinds' folder, disk budget, and default sizes: [The VM folder](hosts.md#the-vm-folder). |
| `[sandboxes] runtime_path` | found on `PATH` | The runtime's CLI, which the provisioner runs. |
| `[hosts.NAME]` | none | An [SSH host](#on-another-host): `ssh`, `runtime`, `runtime_path`, `ssh_config`, and `tags`, its sandboxes' tags; `vendetta = true` (and `vendetta_path`) for one whose own Vendetta's sandboxes are [attached to](#attach-to-another-vendettas-sandbox). |
| `[worker] tags` | `[]` | This host's tags, as a place agents run. |
| `[sandboxes] image` | `"vendetta-sandbox"` | Local image name; builds are tagged with the Vendetta version, pulls with their sources' hash. |
| `[sandboxes] registry` | `ghcr.io/vendetta-corp/vendetta-sandbox` | Where CI publishes the images, each tagged with its sources' hash. `""` builds it locally. |
| `[sandboxes] cpus`, `pids` | unlimited | Each sandbox's CPUs and processes. |
| `[sandboxes] max_projects` | unlimited | The most sandbox projects. |
| `[sandboxes] memory` | `"2g"` | Each sandbox's memory limit. A sandbox is never unlimited. Each idle Claude takes about 200 MiB. |
| `[sandboxes] prefix` | `"vendetta-"` | Prefix of container and volume names. |
| `[sandboxes] claude_proxy` | `"socket"` | How Claude reaches the Claude proxy: `socket`, or `token` for a Claude version whose socket mode broke. |
| `[sandboxes] checkouts` | `"~/projects"` | Where new and cloned sandbox projects are made. |
| `[sandboxes] instructions` | `""` | Instructions every agent in your sandbox projects and people's follows, as Claude's managed `CLAUDE.md` (read-only at `/etc/claude-code`). A change reaches each sandbox's next session, people's after `vendetta people update`. A person's Master gets none. |

A name is typed as you like: capitals, spaces, and other characters fold into the
sandbox's name, `a-z 0-9 _ . -`, lowercase, with one `-` for each run of anything else,
trimmed, at most 63 (`Test 626` becomes `test-626`). A new or cloned project's folder takes
the folded name, so folder and sandbox match; an existing folder keeps its own name
(`~/projects/MyApp` runs as `myapp`). Refused only when nothing usable is left, when it
folds to one of Vendetta's own names or `chats`, or when another sandbox
project already has it, which the refusal names.

## Commands

| Command | Does |
|---|---|
| `vendetta sandbox image build` | Gets [this install's image](#the-image). |
| `vendetta sandbox image build --local [--claude VERSION]` | Builds it here with this install's Vendetta. |
| `vendetta sandbox update-all [--wait]` | [Moves every sandbox onto this install's image](#updates): what the worker does by itself after an install. |
| `vendetta sandbox image refresh` | Gets it again when this install's differs from the last one (keeping a pinned Claude), and recreates stopped sandboxes onto it, counting one whose runtime calls it running as stopped when this host proves its process gone (never for a runtime on another host or in a VM); running ones are named, never stopped. On a person's worker, it waits up to 15 minutes for that worker to move its running sandboxes itself as their agents finish. One whose agents are busy longer is named, and moves later the same way; it fails, and `people update` with it, when a stopped one could not be recreated, or when that worker's own update failed or it does not answer. |
| `vendetta sandbox create NAME` | For a listed project: clones the repo, creates the volumes, and starts the container, or whichever of these is missing after one that failed. |
| `vendetta sandbox start NAME` / `stop NAME` | Stopping ends every agent; they show as exited and resume later. It stays stopped, with [messages that wait](#its-chats), until you start it, resume a chat, or send another message, or an [update](#updates) recreates it. |
| `vendetta sandbox recreate NAME [--stop]` | Moves a stopped sandbox onto the current image, keeping its login, history, and clone. The image, the volumes, and room for the new container are there before the old one goes; if the new one then fails, `create` makes it. With `--stop`, a running one is stopped first, and every conversation that was running in it resumes after, on the same conversation; an agent that had no turn yet has nothing to resume and is named as not resumed. A person's Master that ran starts again, turn or not. |
| `vendetta sandbox remove NAME [--purge [--force]]` | Removes the container. `--purge` also deletes its volumes (login, its own transcripts and history, `~/projects`) and the clone. [What the history already has of its chats](#its-chats) stays. [Work that is nowhere else](#what-a-removal-would-lose) needs `--force`. A running sandbox is read before it stops, and goes on running when refused; and again after, for work that came meanwhile. |
| `vendetta sandbox status [NAME] [--json]` | State (as your worker reads it while it runs, with why a sandbox cannot be reached), image (current only when it is what this install builds), memory, link, agents, and unfetched branches, or why they could not be read (`unfetched` is `null` then). |
| `vendetta sandbox login NAME` | Runs `claude` inside, for `/login`: only for a project that does not have your Claude ([sharing](people.md#sharing)). |
| `vendetta sandbox fetch NAME` | Brings the sandbox's branches into your repo as `refs/remotes/sandbox/*`. One the sandbox no longer has goes from there too, unless nothing else has its commits: then it stays, and `fetch` names it. For one rewritten there, `fetch` says how to keep the commits it had, when nothing else has them. When a sandbox gets a new clone, what only the last one's fetches brought moves to `refs/remotes/sandbox-kept/NAME-COMMIT` first, and a line says so. |
| `vendetta sandbox update NAME [REF]` | Sends your `REF` (default: your current branch) into the sandbox, as `refs/remotes/owner/*`. |
| `vendetta sandbox shell NAME` | A shell in the clone. |
| `vendetta sandbox runtimes` | What a new project can run on here: the container runtime, `vm`, and `microvm`, each available or why not, VMs' default sizes, and the disk budget. |

## The image

CI builds the image from each push to `main` that changes what it is built from and
publishes it in `[sandboxes] registry`, tagged with a hash of those sources
(`integrations/sandbox/sources.sh`) and labeled with its commit. It keeps them for 14
days, and a release's for good. An install pulls the one with its own hash, which
`install.sh` records from a clean checkout. Where there is none, it says so and stops: wait for CI and run
`vendetta sandbox image refresh`, or build it here with `vendetta sandbox image build
--local`, which an install of an unpushed commit or uncommitted changes, or a change to
`integrations/sandbox/`, needs.

These always build locally: token mode, a pinned `--claude`, Docker as a user other
than 1000, and `registry = ""`.

A local build copies this install's binaries into the image. Where they cannot run on its
Fedora (a host with a newer glibc), it compiles them instead from the install's clean
checkout (`install.toml`, written by `install.sh`) in the Dockerfile's Rust image, with
Podman or Docker, keeping cargo's cache in the `vendetta-sandbox-cargo` volume so the next
compile is incremental; `CARGO_BUILD_JOBS` caps its jobs and CPUs. That image stays current
until the install's image sources change.

## Updates

After an install, the worker moves every sandbox onto the new image by itself, a minute
after it starts and every 15 minutes while one is behind. A run that failed because this
install's image could not be pulled yet is tried again then; any other failure waits for the
worker's next start or `update-all`. `vendetta sandbox update-all`
starts the same job now; `--wait` waits for it to end. The job:

- gets this install's image, as `image build` does (keeping a pinned Claude);
- recreates each stopped sandbox at once, and each running one when none of its agents
  is working, asking for approval, or waiting on its question, one at a time, then
  resumes every conversation that was running in it, declared agents' too; one it could not
  resume is named in the worker's log. Volumes and the clone are kept. One
  still busy after 100 minutes waits for the next run;
- then removes the sandbox images nothing uses: here, all but the current one (and
  people's); on each SSH host, all but the one copied last.

While a sandbox is recreated, the apps and the chooser show it as updating, and sends to
it are refused until it runs. An SSH host gets only the layers it does not have.

A sandbox still on an image whose link this install no longer speaks reads unreachable,
`protocol mismatch` in `vendetta sandbox status`, until `update-all` moves it; meanwhile
your worker tries it again every 30 seconds.

## Your Claude login

The `claude-proxy` plugin serves your Claude login to every sandbox without copying it.
Each sandbox gets its own Unix socket (in `~/.local/state/vendetta/sandboxes/NAME/claude`),
which the sandbox's link to your worker serves inside at `/run/vendetta-link/claude/claude.sock`:
each connection is carried over the link, so a sandbox on another host reaches it the same
way. What you share with it is mounted at `/run/vendetta-tools`. Claude inside runs its native socket
mode (`ANTHROPIC_UNIX_SOCKET`, with `CLAUDE_CODE_OAUTH_TOKEN=ssh-placeholder` and
`CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`, set in the image), sends no credential, and
contacts nothing else. The proxy adds your current token and forwards only Claude's model
requests (`/v1/messages`, `count_tokens`, `/v1/models`, and your account's policy), and reads
of your plan's usage, to Anthropic, streamed. Your account's policy is kept for a day, refreshed once it is 10 minutes old,
so a sandbox's Claude starts without waiting on it. Everything else is refused.

- Agents in a sandbox use your plan's limits, and the proxy counts what each sandbox
  used, but they never see your token.
- Only Claude refreshes your login. When it is about to expire and no Claude of yours is
  running, the proxy sends one short `claude -p` request as you, which refreshes it. If that fails,
  sandboxes' Claude says your login is unavailable: run `/login` in your own Claude.
  Vendetta's own read of the login's models never causes that request.
- `vendetta claude-proxy status` shows the login's expiry and each sandbox's state, last
  use, requests, tokens, and whose login it takes (this worker's or, joined, the
  [coordinator's](coordinator.md#where-each-claude-login-comes-from)).
- omp in a sandbox takes the same login through the same socket: the sandbox's worker starts
  it with `VENDETTA_ANTHROPIC_UNIX_SOCKET` naming the socket and `ANTHROPIC_BASE_URL`
  `http://claude.vendetta.invalid`, which Vendetta's omp extension sends to it. omp's own
  `/login` is never used there. A sandbox with its own Claude login gives omp none: omp
  keeps its own. omp on the host can take the [coordinator's
  login](coordinator.md#where-each-claude-login-comes-from) the same way.
- Codex and agy take your Codex and Google logins once the project is granted them:
  `vendetta share PROJECT --codex --agy`. The link then serves `codex.sock` and `agy.sock`
  beside `claude.sock`, and the sandbox's worker starts them on a loopback bridge to those
  sockets with a placeholder key, and omp's Codex and Antigravity models on the sockets. Not granted, each keeps its own
  login, signed in inside the sandbox. Codex with neither is not started: the start fails
  with `login_missing` instead of waiting at Codex's sign-in.
- `sandbox image build` checks that the image's Claude, omp, and Codex still work with the proxy:
  each, with no network, must answer through a stand-in socket. If a Claude version
  breaks socket mode, the build fails and says so. Build with an older `--claude`, or set
  `[sandboxes] claude_proxy = "token"`, where Claude sends a fixed dummy token to a
  forwarder inside the sandbox, which relays it to the same socket. In token mode
  Claude does not fetch your account's policy.
- Unix socket paths are at most 107 bytes, 103 on macOS: keep `XDG_STATE_HOME` short.

## Your git login

Git to github.com uses your own GitHub when you connect it ([plugins](plugins.md#github)):
the sandbox's `/run/vendetta-providers` holds your providers' `gitconfig`, which the
image's `/etc/gitconfig` includes, and the link serves their sockets at
`/run/vendetta-link/providers`; the token stays on the host.

With `[plugins.git-proxy]` (see [plugins](plugins.md#git-proxy)), the `git-proxy`
plugin serves your git login for the hosts it lists. Each sandbox gets `git.sock` and a
`gitconfig` in its own folder (`~/.local/state/vendetta/sandboxes/NAME/git`). The
`gitconfig` is mounted at `/run/vendetta-git`, which the image's `/etc/gitconfig`
includes; the link serves `git.sock` at `/run/vendetta-link/git/git.sock`. It rewrites each host's
`https://HOST/`, `ssh://git@HOST/`, and `git@HOST:` remotes to `http://vendetta-git/HOST/`,
reached through `git.sock` as a SOCKS proxy. The proxy adds your token and forwards only
git's clone, fetch, and push (smart HTTP) to `https://HOST`. Everything else is refused,
Git LFS included.

- Agents in a sandbox clone, fetch, and push every repo your login can, as you. A host with
  `push = false` takes clones and fetches only.
- A sandbox made with the git login has its clone's `origin` set to your repo's own
  remote when that remote is on one of the hosts, so agents can `git push origin`. It is
  the URL without user info (`https://USER:PASSWORD@HOST/…` becomes `https://HOST/…`), and
  over `https://HOST/…` for an `http://` remote, and for an SSH one with a port or a user
  other than `git`.
- `vendetta git-proxy status` counts each sandbox's git requests and refusals.
- Without the plugin, git in a sandbox has no login for those hosts. It needs no Claude
  proxy, nor the Claude proxy it.

## Skills and MCP servers

The `vendetta`, `vendetta-teams`, `vendetta-pages`, and `vendetta-alerts` skills are library
skills like any other: a sandbox gets them when its project's [Sharing list](people.md#sharing)
has them. Nothing is written into its `~/.claude/skills`; a skill of an agent's own stays.

A sandbox's Claude loads the plugin of the skills and MCP tools on its project's
[Sharing list](people.md#sharing), from `/run/vendetta-tools/shared`, which its own harnesses register
([skills and tools](skills-and-tools.md)): one MCP server, `vendetta`, lists
the tools picked for it, and their servers run on the host, never inside. A sandbox's own
skill or server of the same name is not replaced: `vendetta tools status` lists it, and you
settle it with `vendetta skill import`, a rename or a skip.

What agents add themselves stays when the sandbox is recreated: `claude mcp add`
(user and local scope), `~/.claude/skills`, and installed plugins live in the Claude
volume, and `~/.local/share` is a volume of its own (`NAME-tools`), where uv, pipx, and
npm put the tools their servers need. `~/.gitconfig` (git's global config, such as
`user.name`) and `~/projects` (other repositories agents clone) link into that volume.
`remove --purge` deletes all three.

## Its chats

What is said in a sandbox is kept on this computer, where nothing in the sandbox can change it: conversations
with Claude, as those outside. They stay when the sandbox stops, and when it is removed, also with
`--purge`, until you delete each chat. What was not copied
yet, such as what was said while the link was down, goes with the volumes. A stopped sandbox's chat
can't be deleted: start it first. With a
[coordinator](coordinator.md) they are copied there too, for your own sandboxes; not another person's. 4 GB of a chat and
10 GB of a sandbox are kept at most; a chat that reaches it says "Saved only up to here". The sandbox needs an image of this version ([`update`](#commands) it).

A message you write to a Claude in a sandbox is saved on this computer first. It waits there while the
sandbox is busy, stopped, or not reachable, and goes once. One you write to a chat that ended starts the
sandbox and its Claude. One that waited already when you stopped the sandbox doesn't: it goes once its
Claude runs again. Photos and files go at once or not at all.

## Branches

Commits in a sandbox are yours by default: its git gets your `user.name` and `user.email`
from this host's git config each time it starts (a person's sandboxes get none). An
agent's own `git config` wins.

Agents commit on the clone, at
`~/.local/state/vendetta/sandboxes/NAME/NAME`. `fetch` copies its branches into your
repo under `refs/remotes/sandbox/`, without tags. `update` hands the sandbox a bundle of
your branch, and the sandbox fetches it from there.

### What a removal would lose

`remove --purge` and `project remove` name the work in the sandbox that is nowhere else:

- branches not fetched, and commits only a tag or a detached worktree has;
- uncommitted changes and stashes, in every worktree and submodule;
- a rebase or merge not finished;
- a submodule's commits that no remote of it has;
- and whatever could not be read, with why.

For a project's folder that goes too, it is every commit that no remote has. Of the commits that
only a tag has, in that folder or a submodule, it names those made there in the last 90 days, while
the worktree they were made in is still there: it takes the others to have come with the tag. In a
repository without a remote it names them all.

The sandbox's `~/projects` goes too, and so do the folders of agents started without a project
(`chats`): each repository there is named the same way, by the commits that no remote has. So is one
in an ignored folder of the clone or of a project's folder. A bare clone keeps no record of what its
remote has, so all its commits count. A remote at a path in the sandbox does
not count, as it goes too. Files in no repository are only counted, and need no `--force`.

Ignored files go unsaid: a `.env` or a build folder in the clone is deleted with it. A file only
the agent's own `~/.gitconfig` ignores counts as a change.

**The clone belongs to the container.** Anything that runs git in it, or reads its
config, can run what the container put there (`core.fsmonitor`, hooks). Vendetta only
fetches from it and never runs anything inside it. Do not `cd` into it on the host: a
shell prompt that shows git status is enough.

## Inside the image

Fedora (the bootc base the VM and machine images share), tmux, git, a pinned Claude Code with its autoupdater off, a pinned omp, Codex, and agy, each checked
against its release's checksum, and Vendetta's worker, tmux plugin, changes and apps plugins,
and Claude, omp, Codex, and agy harnesses, all root's in
`/usr/local/bin`. The worker runs inside with the Claude Mod, and each start installs Vendetta's
omp extension. omp's folder (`PI_CODING_AGENT_DIR`, its sessions and extensions) is in the state
volume, so a recreate keeps its conversations; so are Codex's (`CODEX_HOME`) and agy's
(`~/.gemini`).
Codex trusts the clone, runs Vendetta's hooks without asking, and never offers an update, unless its
`config.toml` there says otherwise.
A sandbox's first agy asks for a color scheme and for its terms of service: answer them once in its
chat, as its first message waits for them.
Nothing in it is setuid or holds file capabilities, so agents cannot become root inside.

It also holds Chromium's libraries, Xvfb, and fonts (what Playwright's `install-deps chromium`
installs), Noto and DejaVu fonts for Cyrillic text, `xz`, and `unzip`.
Node and browsers are not in it: agents install them under `~/.local/share`, which stays
across recreate. `PLAYWRIGHT_BROWSERS_PATH` points Playwright's browsers there.

**There is no boundary inside a sandbox.** Every agent there runs as the same user, in
bypass mode: any one of them can act as any other, and as the sandbox's worker, and use
your Claude limits through the proxy's socket. The boundary is the container's edge. The host treats everything a
sandbox says as untrusted, names only that sandbox's agents with its keys, and never opens
a path of the sandbox's. The container gets the clone, three volumes (Claude's config,
Vendetta's state, and installed tools), its Claude proxy socket, and nothing else of the host: no Docker
socket, no runtime directory, no published ports. Its network reaches the internet.

## In a VM

A project added with `--runtime vm` or `--runtime microvm` runs its sandbox in a VM of its
own: a full VM (QEMU in your libvirt session, `vendetta-provision-vm`) or a micro VM (Cloud
Hypervisor, `vendetta-provision-microvm`, booting in about 2 s). Both run rootless, need
a writable `/dev/kvm` and `passt`, and boot the same image: the sandbox image's `guest`
target, from CI as `-guest` beside the sandbox image, or built with `image build --local`.
`vendetta sandbox runtimes` lists which runtimes run here, and why one does not.

Their folder, disk budget, and default sizes are `[vms]` ([The VM folder](hosts.md#the-vm-folder)).

What differs from a container sandbox:

- Nothing of this host is mounted. The clone is a disk of the VM's, made from your repo
  and moved as bundles, as on an [SSH host](#on-another-host).
- The link, the attach pane, and shells reach it over vsock through its guest agent, never
  its network, which reaches the internet only: nothing listening on this machine's
  loopback is reachable from it. Your Claude and git logins stay outside.
- `--memory` is its RAM, `--cpus` its vCPUs, `--disk` the cap on its OS disk. Every VM
  counts against [`[vms] budget`](hosts.md#the-vm-folder).
- It restarts after a crash, and after a reboot unless you stopped it.
- People's sandboxes stay in Podman.

## Docker or Podman

| | Docker | Podman |
|---|---|---|
| For | your own sandboxes | yours, and [people](people.md)'s, which run only in Podman |
| Files in the clone | yours (the image's user is your uid) | yours (`--userns=keep-id`) |
| On an SSH host, a VM host, or a machine | its Docker | its rootless Podman, in its own user mapping: nothing is mounted, so no re-owned copy of the image per sandbox |
| Who controls sandboxes | the `docker` group, which is root-equivalent | you alone |
| After a crash | restarted | restarted on Podman 5 and later; on Podman 4, stopped |
| After a reboot | restarted by dockerd, unless you stopped it | on Podman 5 and later, restarted only with linger and `systemctl --user enable podman-restart.service`, stopped ones too; on Podman 4, stopped |
| Memory limit | always | needs the memory controller delegated to the user (systemd's default) |
| Runtime state | dockerd's | under `/run/user/UID`, whatever `XDG_RUNTIME_DIR` says |

Podman 4 wedges a container that its restart policy brings back, so there Vendetta starts
sandboxes without one. A stopped sandbox starts again when an agent starts or resumes in
it, with `vendetta sandbox start NAME`, or, for a person's, `vendetta people update PERSON`.

People's sandboxes run in your rootless Podman, named `vendetta.NAME.PROJECT` and labelled
with the person; each person's Vendetta acts only on its own. `[people]` sets their
sandboxes' memory, CPUs, processes, and how many each may have
([people](people.md#what-add-makes)). A sandbox sees only its own clone, volumes, and
Claude proxy socket: never another's, a worker's socket, or your files.

## What differs from local agents

- **Teams.** A host agent's agents in a sandbox join its team, muted, as on the host: their
  finished turns, questions, and errors reach it. A manager inside a sandbox leads only
  members in that sandbox.
- No Master, no session profiles, and only providers the image has (Claude, omp, Codex, and agy). A new
  agent with none named takes your default harness when it is one of those, else Claude.
- A [project file](project-file.md#sandbox-projects) in the clone runs its agents and
  teams in the sandbox, trusted from the host.
- No terminal placement: sandbox agents always run in the sandbox's tmux.
- The chooser's preview is read-only; Enter opens the agent. Sandbox agents and projects carry
  a sandbox badge, and a stopped or unreachable sandbox's agents show that state, dimmed.
- The pane that shows a sandbox's tmux outlives the sandbox: when it stops, is updated, or
  its SSH host goes away, the pane says so and attaches again once the sandbox runs, so its
  session and your client stay. `q` closes it. After an install it runs the new binary
  within seconds, still attached.
- A schedule in a sandbox project starts a new agent in the sandbox, or with `--reuse`
  prompts the conversation its first run started there, resumed once exited and replaced
  only once the sandbox no longer has it. An exact `--session-id` is the host's only.
- A schedule its agents add inside (`vendetta schedule add`) is the sandbox's own: its
  scheduler, beside its worker, runs it, and keeps it across a stop or recreate. A
  one-time run missed while the sandbox was down runs once when it starts again.
- `vendetta secret` works inside a sandbox: its worker hands the call to the host, which
  asks you for approval there as for any agent (the card names the sandbox), and values
  come back only into the command `exec` runs inside. No vault or provider runs in a
  sandbox. See [secrets](secrets.md).
- An agent's `vendetta alert` and `vendetta timer` stay inside its sandbox, and `[auto_delete]` deletes the host's
  conversations only.
- `vendetta diff` works inside a sandbox: its worker hands the command to the host's
  [changes](changes.md) plugin, which follows the clone's branches by fetching from it. A
  change's Uncommitted view does not read a sandbox's work tree.
- `vendetta apps` works inside a sandbox through the host's [apps](marketplace.md) plugin:
  an app's page and state live in your pages folder, and the agent reads and writes the
  state with `vendetta apps state`. `vendetta apps add` takes an app only from inside the
  sandbox's clone.
- Telegram, Discord, and the apps send a sandbox agent photos and text, not documents.
  A page its reply links is copied from the sandbox as `NAME--page`, from a sandbox on another
  worker as `WORKER~NAME--page`. It shows in the chats of that sandbox only: of names that
  begin alike, the longest one's, and a shared page's before that of a sandbox named like the
  person. A page whose name there would be another's is not copied: name it without `--`.
- A stopped sandbox's conversations show as exited. Resuming one, or starting an agent in
  the project, starts the sandbox.
- When its link is down, its agents keep their last state, marked unreachable, and refuse
  input until it is back. Nothing is queued or repeated. Its Claude and git reach your
  proxies only through the link: requests in flight when it drops fail, and Claude and git
  retry as they would on any network error.
