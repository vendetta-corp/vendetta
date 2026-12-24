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
minutes). Sizes default to `[vms]`'s ([below](#the-vm-folder)). One VM is
made at a time per worker.

The VM reaches the coordinator at `[coordinator] url`. A coordinator on this machine, on
loopback, it reaches at `169.254.86.1`, on whatever network this machine is: its network
takes that address to this machine's loopback. Such a host reaches every service listening
there, so prefer a coordinator URL it reaches over the network. With a coordinator on
`[::1]` (give it a 127.0.0.1 address), such a host cannot be made. Any other VM, and every
VM sandbox, reaches nothing on this machine's loopback.

A made host takes Claude and git from the coordinator's [proxies](coordinator.md#claude-and-git-from-the-coordinator)
over its link: nothing of your logins is copied into it. The coordinator never syncs a
[credential](coordinator.md#synced-credentials) to it, never runs the Master or relays the
coordinator's plugins on it, never gives it a job that runs once, and refuses it making hosts
of its own or publishing [releases](coordinator.md#update-every-host). It takes none of your
devices from the coordinator, nor gives it any: pair a phone with the coordinator, since one
paired only with the host's own app gets no pushes while the host is linked.

A plugin can add kinds that are not VMs: runs, machines a service starts for an agent. Start an
agent [on one](projects.md) and it is made with it; it leaves when it ends, and is removed once its
worker has been gone for 10 minutes. It takes Claude from the coordinator, git from its own service,
and is not started, stopped, or updated. `vendetta host list` shows the runs made here, and
`vendetta host destroy` ends one. Once its plugin is not installed any more, that only removes it from
your fleet, and it may go on at its service.

## Manage them

| Command | Does |
|---|---|
| `vendetta host list [--json]` | Hosts made here (kind, state, sizes, disk used, linked) and your `[hosts]` SSH hosts. |
| `vendetta host start NAME` / `stop NAME` | A start waits until its worker links again. |
| `vendetta host update NAME` | A new OS disk on this install's host image; its home disk (`/home`, the worker's state, its Podman store) stays. A running host is stopped and started again. Vendetta inside updates with the [fleet](coordinator.md#update-every-host). |
| `vendetta host shell NAME [-- COMMAND]` | A root shell inside, through its guest agent. |
| `vendetta host destroy NAME [--yes]` | Its worker leaves the coordinator, and its VM and every disk of it go. Refused while its agents run, naming them. |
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
