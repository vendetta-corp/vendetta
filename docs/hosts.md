# Hosts

A worker joined to a [coordinator](coordinator.md) can make more hosts as VMs on its own
machine. Each runs a Vendetta worker that joins the same coordinator by itself, so its
agents show in the chooser, `vendetta agent`, and the coordinator's app like any worker's. An app
connected to one worker doesn't show them, as a made host is a computer of its own.

| Kind | What it is |
|---|---|
| `vm` | A full VM (QEMU in your libvirt session). Runs agents and container sandboxes. |
| `microvm` | A micro VM (Cloud Hypervisor) that starts in seconds. Runs agents only. |

Both are rootless and need a writable `/dev/kvm` and `passt` (2024_11_21 or newer for `microvm`). `vendetta host options`
says which kinds this worker can make, and why one cannot.

## Make one

```sh
vendetta host create lab --kind vm --cpus 4 --memory 8g --disk 40G --tag gpu
```

It prints each step: `image` (this install's host image, from CI as `-host` beside the
sandbox image, or built with `vendetta sandbox image build --local`), `disks`, `boot`,
`enroll`, and `linked`. The worker asks the coordinator for a single-use code for the new
host and hands it to the VM inside its seed disk, never on a command line or in a log.
The VM joins with it as `lab`, tagged `gpu`, and the create ends once it links (within 3
minutes). Sizes default to `[vms]`'s ([below](#the-vm-folder)). One VM is
made at a time per worker.

The VM reaches the coordinator at `[coordinator] url`. A coordinator on this machine, on
loopback, it reaches at `169.254.86.1`, on whatever network this machine is: its network
takes that address to this machine's loopback. Such a host reaches every service listening
there, so prefer a coordinator URL it reaches over the network. With a coordinator on
`[::1]` (give it a 127.0.0.1 address), such a host cannot be made. Any other VM, and every
VM sandbox, reaches nothing on this machine's loopback.

A made host takes Claude and git from the coordinator's [proxies](coordinator.md#claude-and-git-from-the-coordinator)
over its link: nothing of your logins is copied into it. What runs there still uses your git
login through that proxy, so it can push wherever that login can. `push = false` under the git
host in `coordinator.toml` (`[plugins.git-proxy.hosts."git.example.dev"]`) stops that, for
every worker that uses the proxy. The coordinator never syncs a
[credential](coordinator.md#synced-credentials) to it, never runs the Master or relays the
coordinator's plugins on it, never gives it a job that runs once, and refuses it making hosts
of its own or publishing [releases](coordinator.md#update-every-host). It takes none of your
devices from the coordinator, nor gives it any: pair a phone with the coordinator, since one
paired only with the host's own app gets no pushes while the host is linked.

A plugin can add kinds that are not VMs: runs, machines a service starts for an agent, such as
[GitHub's runners](#github-actions). Start an
agent [on one](projects.md) and it is made with it; it leaves when it ends, and is removed once its
worker has been gone for 10 minutes. One that is over at its service is removed within about two
minutes, even if its worker is still linked or names agents. While the service does not answer, none
is removed. It takes Claude from the coordinator, git from its own service,
and is not started, stopped, or updated. `vendetta host list` shows the runs made here, and
`vendetta host destroy` ends one. Once its plugin is not installed any more, that only removes it from
your fleet, and it may go on at its service.

## What its agents can do

A made host, a VM or a run, is yours to use from every other worker, and its agents reach no other
worker's.

| Its agents can | They cannot |
|---|---|
| Be listed, read, prompted, managed, and stopped from any of your workers | List, read, prompt, start, or stop an agent of another worker, the Master included |
| Run teams of the host's own agents, which you change from any of your workers | Put an agent in a team led elsewhere, or take one from elsewhere into theirs |
| Ask you for approvals, which you allow or deny from any of your workers, and set timers, which you cancel from there | See, answer, or cancel what another worker's agents wait for |
| Mute, order, and pin the host's own agents | Change another worker's agents', or the pinned projects |
| Work in checkouts there, and be launched there for any project | Rename or trust a project, change where it runs, or run the agents a project file declares |
| Run the schedules you place on the host | See, make, change, or run another schedule |
| Use the skills and MCP servers installed there | Use or change the coordinator's [shared ones](skills-and-tools.md) |

Another worker's manager can start agents on a made host for its team. It hears from them in
team updates as from any member: the update names the host, and quotes all the host sent.
A host gets six updates a minute to one manager; what is over alerts you instead.

An answer you type for one of its agents, such as a code, is taken in a terminal on the host only:
other workers have no key to seal it with. You can deny it from there.

Its teams, mutes, and order hold at most 256 of its agents each, and its pins 16. An agent
started past that runs, but starts unmuted, so it alerts you itself, and outside its team
once the teams are full. All of it goes when the host is destroyed. A host that changes them
over 120 times at once waits for the rest, two a second.

`vendetta` on the host itself has the same limits, for you too. Refused calls start
`provisioned_host`; a refused change to teams, mutes, order, or pins starts `shared_refused`.
Manage the fleet from one of your own workers.

A made host is told every project's name, git address, checkout paths, default place, and workflow
names, and your other workers' names, ids, systems, and tags. It is also told which of its own
agents a project file declares, the fleet's teams,
mutes, order, and pins with their chats' ids, the shared settings that apply to it, placement
rules, and plugins, and which workers run the Master and the
[jobs that run once](coordinator.md#jobs-that-run-once).

Beside its agents, everything on the host can use what the host is given:

| | A VM | A run on GitHub Actions |
|---|---|---|
| Model logins, through the coordinator and never the logins themselves | yes | yes, while the run lasts |
| Git | your login's, through the coordinator | the one repository, with the token you made for it |
| Your network | what your machine reaches, but [not its loopback](#make-one) | the coordinator's port, with the Tailscale rule below |

On a runner that is the agent, which asks for no permission there, the project's code, its
dependencies, and the actions in the workflow. The token stays valid after the run, and code there
can add machines with the runner's Tailscale tag. A copy of the runner's own login to your
coordinator stops working once the run is removed, within about two minutes of its end while the
worker that started it is linked and GitHub answers.

## GitHub Actions

An agent can run on a GitHub Actions runner: 4 cores and 16 GB, free for public repositories. Private
ones get 2 cores and 8 GB.

```sh
vendetta agent create --place github --project shop --prompt "Find why the arm build is slow"
vendetta agent create --place github-login --project shop --prompt "Fix the login test"
```

`github` starts a new runner, named after the agent's `--name`, else the project. `github-login` is the runner of that name,
started if there is none: agents that share a name share the runner. A runner ends 10 seconds after
its last agent does, and its job shows how the first one ended. Restarting that one counts as stopping
it: the job passes, however its new process ends.

The worker that starts them needs `vendetta plugin install sandboxes`, GitHub's
[`gh`](https://cli.github.com) logged in with write access to the repository, and a
[coordinator](coordinator.md) with a [Claude login](coordinator.md#claude-and-git-from-the-coordinator),
at a `[coordinator] url` on your tailnet. The project's `origin` names `github.com` itself: one that
goes by an alias from your SSH config is not offered. Each repository then needs these:

**The workflow**, on the default branch. Your project's own setup goes where the comment is, and
VERSION is the release of Vendetta you run (`vendetta --version`), written `v1.2.3`:

```yaml
# .github/workflows/vendetta.yml
name: Vendetta agent
run-name: ${{ inputs.name }}
on:
  workflow_dispatch:
    inputs: { name: {}, run: {} }             # Vendetta fills these in
permissions:
  contents: read
  id-token: write                             # for Tailscale
cache-mode: read                              # an agent saves none that your other workflows restore
jobs:
  agent:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v5
        with: { token: "${{ secrets.VENDETTA_GH_TOKEN }}" }
      # the project's own setup: toolchains, caches
      - uses: tailscale/github-action@064b10558093f38325e838ddea35486bdc6b1d5c # v4.4.0
        with:
          oauth-client-id: ${{ vars.TS_CLIENT_ID }}
          audience: ${{ vars.TS_AUDIENCE }}
          tags: tag:vendetta-run
          log-mode: quiet
      - uses: vendetta-corp/vendetta/integrations/github-action@VERSION
        env: { GH_TOKEN: "${{ secrets.VENDETTA_GH_TOKEN }}" }
```

The runner has 10 minutes from the start to join, and the queue, your setup and Tailscale all count.
Keep the setup short, and leave a long build to the agent.

If yours is no release, such as a build of main, write `main` for VERSION, or in Vendetta's own repository
use `./integrations/github-action`. The runner then installs GitHub's build of the commit your worker runs,
which GitHub keeps for 30 days when that commit's `after-merge` run on main is green. Without one, as for a
build of your own, it takes the newest such build of main, which also works with an older coordinator. The
run's log says which it took and why. A release after `@` does not change that: it picks the action's script,
not the Vendetta installed. So a build of main runs in a job that holds the token agents push with.

**Tailscale**, by which the runner reaches your coordinator. In the policy file, let the tag reach the
coordinator's port and nothing else: code on the runner can add machines with this tag, also after the
run is over. A rule that lets everything (`*`) reach everything covers the tag on both sides. Narrow
its source, or the runner reaches all your machines; and its destination, or code on the runner reads
all their names and addresses, and they can open its ports.

```json
"tagOwners": { "tag:vendetta-run": ["autogroup:admin"] },
"grants": [
  { "src": ["tag:vendetta-run"], "dst": ["COORDINATOR"], "ip": ["tcp:443"] }
]
```

`COORDINATOR` is its Tailscale Service, such as `svc:vendetta-coordinator`, or both its Tailscale
addresses, IPv4 and IPv6, each an entry of its own; the port is the one in your `[coordinator] url`.
Then add an OpenID Connect credential under **Trust credentials**: issuer GitHub, the scope `auth_keys` (write),
the tag `tag:vendetta-run`, and as its subject the one branch that may use it,
`repo:OWNER/NAME:ref:refs/heads/main`. For a repository made, renamed or moved after 15 July 2026 it
has the IDs: `repo:OWNER@OWNER_ID/NAME@REPO_ID:ref:refs/heads/main`. Save its client ID and audience,
which are no secrets, as the repository's variables `TS_CLIENT_ID` and `TS_AUDIENCE`.

**The token** agents push with: a [fine-grained one](https://github.com/settings/personal-access-tokens/new)
for this repository alone, with **Contents** and **Pull requests** set to read and write. Save it as
the repository's secret `VENDETTA_GH_TOKEN`. Pushes made with it start your other workflows.
Without it a new run fails with "github-NAME ended before its worker linked: Input required and not
supplied: token" and a link to the run's page.

What to know before you use it:

- **Everything on the runner can use that token and your model logins**:
  [what an agent there can reach](#what-its-agents-can-do).
- Whoever can push to the repository can write a workflow that reads its secrets.
- **A public repository's logs are public.** Vendetta's action prints how the run is going, never
  prompts or replies, and hides the coordinator's address. The run's name shows. Never turn on debug
  logging there: it shows all that Vendetta sent the run, the coordinator's address too.
- An idle agent keeps its runner until you stop it, or for the 6 hours GitHub gives a job. Private
  repositories pay by the minute. GitHub's terms want its runners used for the repository they run in.
- What was not pushed goes with the runner.

`vendetta agent options` says why a repository cannot start one.

A run whose repository is gone, or hidden from `gh`'s login, is cleared by itself six days after it
started, when GitHub has ended any job of it.

## Manage them

| Command | Does |
|---|---|
| `vendetta host list [--json]` | Hosts made here (kind, state, sizes, disk used, linked) and your `[hosts]` SSH hosts. |
| `vendetta host start NAME` / `stop NAME` | A start waits until its worker links again. |
| `vendetta host update NAME` | A new OS disk on this install's host image; its home disk (`/home`, the worker's state, its Podman store) stays. A running host is stopped and started again. Refused while its agents run, as `destroy` is; one you stopped first stays stopped. This updates the Vendetta inside too, which is the image's. A [rollout](coordinator.md#update-every-host) leaves made hosts out, linked or not: update each after it, once its maker has the release. |
| `vendetta host shell NAME [-- COMMAND]` | A root shell inside, through its guest agent. |
| `vendetta host destroy NAME [--yes]` | Its worker leaves the coordinator, and its VM and every disk of it go. Refused while its agents run, naming them: `vendetta host stop NAME` first gets around it. A run goes once it is over at its service, whatever runs there. |
| `vendetta host options [--json]` | The kinds this worker can make, their default sizes, and the VM folder's budget. |
| `vendetta vm prune` | Removes VM base images nothing uses, and says what the VM folder holds. |

Each command but `shell` takes `--at WORKER` to make or manage the hosts another worker of
the fleet makes, through the coordinator. Every host counts against `[vms] budget` and
`min_free`.

A full VM host runs its sandboxes in its rootless Podman (`[sandboxes] runtime = "podman"`);
a micro VM host runs none (`runtime = "none"`).

## The VM folder

VM hosts and [VM sandboxes](sandboxes.md#in-a-vm) share one folder and its limits:

```toml
[vms]
# dir = "~/.local/share/vendetta/vms"
# budget = "40G"            # the most the folder may hold, allocated
# min_free = "30G"          # free space its filesystem keeps; nothing new is made below it
# images = "podman"         # the container runtime that builds and pulls the images
# cpus = 2                  # each VM's default vCPUs
# memory = "2g"             # and RAM
# disk = "20G"              # and OS disk, thin
# libvirt = "qemu:///session"
# cloud_hypervisor = "~/bin/cloud-hypervisor"   # micro VMs' programs, when not on PATH
# ch_remote = "~/bin/ch-remote"
# passt = "~/bin/passt"
```

A create past `budget`, or below `min_free`, is refused `vm_disk_budget`, naming the
figures. `vendetta vm prune` removes base images no disk uses; `sandbox update-all` does
too.
