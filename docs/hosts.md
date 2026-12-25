# Hosts

A worker joined to a [coordinator](coordinator.md) can make more hosts as VMs on its own
machine. Each runs a Vendetta worker that joins the same coordinator by itself, so its
agents show in the chooser, `vendetta agent`, and the apps like any worker's.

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
minutes). Sizes default to `[vms]`'s ([below](#the-vm-folder)). One host is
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

## What its agents can do

A made host is yours to use from every other worker, and its agents reach no other worker's.

| Its agents can | They cannot |
|---|---|
| Be listed, read, prompted, managed, and stopped from any of your workers | List, read, prompt, start, or stop an agent of another worker, the Master included |
| Run teams of the host's own agents, which you change from any of your workers | Put an agent in a team led elsewhere, or take one from elsewhere into theirs |
| Mute, order, and pin the host's own agents | Change another worker's agents', or the pinned projects |
| Work in checkouts there, and be launched there for any project | Rename or trust a project, change where it runs, or run the agents a project file declares |
| Run the schedules you place on the host | See, make, change, or run another schedule |
| Use the skills and MCP servers installed there | Use or change the coordinator's [shared ones](skills-and-tools.md) |

Another worker's manager can start agents on a made host for its team. It hears from them in
team updates as from any member: the update names the host, and quotes all the host sent.
A host gets six updates a minute to one manager; what is over alerts you instead.

Its teams, mutes, and order hold at most 256 of its agents each, and its pins 16. An agent
started past that runs, but starts unmuted, so it alerts you itself, and outside its team
once the teams are full. All of it goes when the host is destroyed. A host that changes them
over 120 times at once waits for the rest, two a second.

`vendetta` on the host itself has the same limits, for you too. Refused calls start
`provisioned_host`; a refused change to teams, mutes, order, or pins starts `shared_refused`.
Manage the fleet from one of your own workers.

A made host is told every project's name, git address, checkout paths, default place, and workflow
names, and your other workers' names, ids, systems, and tags. It is also told the fleet's teams,
mutes, order, and pins with their chats' ids, the shared settings, placement rules, and plugins, and
which workers run the Master and the [jobs that run once](coordinator.md#jobs-that-run-once).

## Manage them

| Command | Does |
|---|---|
| `vendetta host list [--json]` | Hosts made here (kind, state, sizes, disk used, linked) and your `[hosts]` SSH hosts. |
| `vendetta host start NAME` / `stop NAME` | A start waits until its worker links again. |
| `vendetta host update NAME` | A new OS disk on this install's host image; its home disk (`/home`, the worker's state, its Podman store) stays. A running host is stopped and started again. Refused while its agents run, as `destroy` is; one you stopped first stays stopped. This updates the Vendetta inside too, which is the image's. A [rollout](coordinator.md#update-every-host) can't: with a made host in the fleet it fails, and every worker goes back. |
| `vendetta host shell NAME [-- COMMAND]` | A root shell inside, through its guest agent. |
| `vendetta host destroy NAME [--yes]` | Its worker leaves the coordinator, and its VM and every disk of it go. Refused while its agents run, naming them: `vendetta host stop NAME` first gets around it. |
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
