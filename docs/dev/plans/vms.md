# VMs and micro VMs: sandboxes and hosts

Forgejo #59 (a sandbox in a full VM), #60 (a sandbox in a micro VM), #61 (a host as a
VM), #62 (a host as a micro VM). Builds on the provisioner contract (docs/plugins.md,
"Writing a provisioner"), SSH hosts' no-bind path (`src/people/sandboxes/ssh_hosts.rs`),
the coordinator's enrollment and proxies (docs/coordinator.md), and leaves #41's
Kubernetes provisioner to its own issue. #57 (`machine-provision`) is not on main yet;
it runs through the link and needs nothing VM-specific.

Status: design, 2026-12-04. Open decisions at the end.

## Spike (2026-12-04, this host)

One image, one kernel: the sandbox image plus `linux-image-cloud-amd64`, `systemd-sysv`,
and `udev` (Debian 13, kernel 6.12, 2 vCPUs, 1 GiB):

| | kernel to init | process wall | systemd multi-user |
|---|---|---|---|
| Cloud Hypervisor v54 (bzImage, qcow2 overlay) | 0.33 s | 0.55 s | 2.3 s |
| Firecracker v1.18 (ELF cut from the bzImage, raw disk) | 0.30 s | n/a: no poweroff on x86 | |
| QEMU q35 / microvm machine | 1.3 / 1.5 s | 1.6 / 1.8 s | |

- `podman export` of a created container gives the flat rootfs (whiteouts applied) in 3 s;
  `mke2fs -t ext4 -d rootfs.tar` builds the ext4 from it **without root** in 3 s, keeping
  every owner and mode (`/home/agent` 1000:1000, the rest root's). 1.2 GiB allocated in a
  6 GiB sparse file; `qemu-img convert` to qcow2: 1.1 GiB. A qcow2 overlay starts at 196 KiB.
- vsock worked in all three (`vmw_vsock_virtio_transport`, a module the guest loads).
- Cloud Hypervisor reads a qcow2 overlay over a backing file with
  `image_type=qcow2,backing_files=on`. A btrfs reflink copy of the raw base costs 0 bytes
  exclusive, but qcow2 overlays are chosen (sizes per file are exact on any filesystem).
- The rootfs boots as-is: no bootloader, no partition table, direct kernel boot with
  `root=/dev/vda` in both QEMU and Cloud Hypervisor.

### Micro VM: Cloud Hypervisor

Picked over Firecracker:

- **Same artefacts as the full VM.** It boots Debian's bzImage and initrd and reads qcow2
  overlays, so #59 and #60 share one base image and one kernel. Firecracker needs an ELF
  kernel and raw disks only: a full copy (or reflink) per sandbox and a second kernel artefact.
- **Rootless networking.** `passt --vhost-user` gives it user-mode networking with no tap,
  no root, and no netns setup. Firecracker takes only tap devices, which need
  `CAP_NET_ADMIN` or a root-made persistent tap per VM.
- **What later issues need:** virtiofs (virtiofsd is installed), VFIO for GPUs, memory
  balloon with free page reporting, `ch-remote` pause/snapshot/restore, landlock and seccomp
  on itself without a root jailer.
- Firecracker's edge (125 ms boot, jailer) does not show: systemd and the worker dominate
  start time either way.

## Shared pieces

### `crates/vm`: the one VM library

Used by both provisioner plugins, for sandboxes and hosts alike. It names no VMM.

- **Folder:** `[vms] dir`, default `~/.local/share/vendetta/vms` (on `/home`, where
  disk-guard measures): `bases/ID/{rootfs.raw,vmlinuz,initrd.img,meta.json}`,
  `disks/NAME/{os.qcow2,seed.img}`, `volumes/VOLUME.{img,json}`. One lock file
  (`vms.lock`) for everything that allocates.
- **Budget:** `[vms] budget` (default `"40G"`) on the sum of allocated blocks
  (`st_blocks`) in the folder, and `[vms] min_free` (default `"30G"`, disk-guard's alert
  floor) on the filesystem. Every call that allocates (a base, a disk, a volume, a start
  that grows nothing still checks `min_free`) refuses with
  `vm_disk_budget: 38.2 GiB of 40 GiB used, 12 GiB free on /home (needs 30 GiB): run
  vendetta vm prune or raise [vms] budget`. Thin disks still grow: each disk's virtual
  size is capped (`disk`, default `"20G"`), and `stats` reports allocated bytes per disk.
- **Image pipeline:** from the container image the core already builds or pulls, so the
  same sources hash labels both. `base_for(image_id)`: create a container (never started),
  export it, `mke2fs -d` into a sparse raw ext4 (size = content × 1.5, min 4 GiB, then
  grown in the overlay), copy `/boot/vmlinuz-*` and `/boot/initrd.img-*` out of the tar,
  and write `meta.json` (image id, sources hash, commit, kernel version). One base per
  image id, raw, used as the backing file of every VM's `os.qcow2`. The spike ran Cloud
  Hypervisor on a qcow2 base only; track A checks a raw backing file there first, and
  keeps the base as qcow2 if it fails (QEMU takes either). `prune` removes bases no disk backs; the
  core's `image_remove` and `update-all`'s cleanup call it.
- **Volumes:** sparse raw ext4 files made with `mke2fs -E root_owner=UID:GID` (the
  image user's), labels in the sidecar JSON. Attached as virtio disks with serial
  `vol-<8 hex of the volume name>`; the seed says which serial mounts where.
- **Seed disk:** a small ext4 (`mke2fs -d`, 0600, a few MiB) per VM with `seed.json`: name,
  hostname, the user, env, volume serials → paths, the guest agent's token, and for hosts
  the enrollment (below). Never the kernel command line: a VMM's argv is world-readable in
  `/proc`.
- **Guest agent client:** dials the guest over vsock, kernel (`AF_VSOCK`, a CID) or
  hybrid (a Unix socket and `CONNECT PORT\n`), sends the token, and runs a command:
  binary-safe stdio, an exit code, optionally a pty with env and a resize channel.
  `vendetta-provision-{vm,microvm} exec NAME [--user U] [--workdir W] [--tty KEY=VAL…] --
  ARGV` is the `exec_command` argv the core runs.

### The guest

- **Image targets** in `integrations/sandbox/Dockerfile` (inside the sources hash already):
  `sandbox` (today's, unchanged), `guest` (FROM sandbox: kernel, systemd, udev, the guest
  agent, `vendetta-guest.service`, `vendetta-sandbox.service`), and `host` (FROM guest:
  rootless Podman, `vendetta-worker.service` and the scheduler as the user's units). CI
  publishes `vendetta-sandbox:latest`, `-guest:latest`, `-host:latest`, each labelled with
  the same commit and hash; an install takes them only on a matching hash, as today.
- **Boot:** direct kernel boot (`root=/dev/vda rw console=ttyS0 quiet`). A systemd
  generator reads the seed (by serial `seed`), mounts each volume, sets the hostname, and
  writes the sandbox's environment file.
- **Guest agent:** `vendetta-guest`, a small binary from `crates/vm` (root, listens on
  vsock port 1024 only). It runs a command as the given user after checking the token;
  nothing else (no file API: copies go through `exec` with a tar on stdin, as for SSH hosts).
  Kernel vsock is reachable from any local user's process, hence the token.
- **Sandbox start:** `vendetta-sandbox.service` runs the unchanged
  `integrations/sandbox/entrypoint.sh` as the image user with the seed's env: tmux, worker,
  scheduler, the Mod. The link is the core's `exec_command` of `vendetta sandbox-report`
  through the guest agent, so `crates/link`, its channels, and every proxy socket under
  `/run/vendetta-link` work unchanged.
- **Host start:** `vendetta-worker.service` and the scheduler, as on any host. On first
  boot `vendetta-enroll.service` runs `vendetta coordinator join URL CODE --name NAME --tag
  ...` from the seed, then deletes the seed copy it read and touches
  `/var/lib/vendetta/enrolled`. A later boot skips it.

### Link transport: vsock

The link, the attach pane, shells, copies, and `sandbox-report` go over vsock through the
guest agent, never the guest's network:

- No address, no listener on the host, no port forward. The guest can reach the host
  only where a host process listens on vsock; Vendetta listens nowhere.
- The link already carries every proxy connection (Claude, git, providers, shared MCP
  servers, the tools gateway) as pipes. Nothing credential-bearing enters the VM: the
  host joins each pipe to its socket, as for any sandbox.
- Kernel vhost-vsock for QEMU (`<vsock model='virtio'><cid auto='yes'/>`, the CID read
  back from libvirt); hybrid vsock for Cloud Hypervisor (a Unix socket, 0600, in the VM's
  runtime folder). Firecracker's would be the hybrid kind, so the client covers it if it
  is ever added.

The guest's network is only for the internet (package installs, what agents fetch):
passt, rootless, for both VMMs (libvirt session's `<interface type='user'><backend
type='passt'/>`; Cloud Hypervisor `--net vhost_user=true,socket=…` to `passt
--vhost-user`). Its connections leave from host sockets, so a host VM reaches the
coordinator on the tailnet, MagicDNS included, with no tailnet node of its own.

## Sandboxes in VMs (#59, #60)

Two provisioners on the existing contract: `vendetta-provision-vm` (libvirt session,
`qemu:///session`, QEMU/KVM) and `vendetta-provision-microvm` (Cloud Hypervisor, each VM a
systemd user unit `vendetta-microvm@NAME.service` with its passt). Both:

- **Images:** delegate to the container runtime (`[vms] images`, default `podman`):
  `image`, `image_label`, `image_tag`, `image_remove`, `images`, `build_command`,
  `pull_command`, `run_once` (the image checks), `image_user`. The build is the `guest`
  target. `create` turns the image into its base when missing.
- **`create`:** `os.qcow2` over the base (cap `disk`), the volumes as disks, the seed,
  then define and start. `spec.memory` is the VM's RAM (balloon with free page
  reporting gives back what the guest frees), `cpus` its vCPUs (rounded up), `pids` goes
  into the seed for the sandbox unit's `TasksMax`. "Restarts unless stopped": libvirt
  `on_crash=restart` plus the autostart flag; the micro VM unit `Restart=on-failure`,
  enabled while started. `setup` installs `vendetta-vms.service`, which starts what is
  marked after a reboot (libvirt session's autostart needs the session daemon running;
  linger as with Podman).
- **`containers`:** each domain or unit as `running`, `stopped`, or `busy`, with the base's
  image id and the labels from the disk folder's `labels.json`.
- **`stats`:** CPU and RSS of the VMM's cgroup (the unit's, or libvirt's `domstats`), memory
  limit = RAM, disk = the overlay's allocated bytes.
- **`stop`:** ACPI shutdown through the guest agent (`systemctl poweroff`), 20 s, then
  destroy. **`remove`:** undefine, delete `disks/NAME`. **`volume_*`:** the sidecar files.
- **`exec`, `exec_command`:** the guest agent. **`endpoint`:** `null`. **`save_command`,
  `load_command`:** refused (`not_supported`): VM sandboxes run on this host only.
- **`describe`:** adds `binds: false` and `kvm: true|false` (and why not: no `/dev/kvm`, no
  VMM binary, no passt, no libvirt session).

### Core changes

- **No binds without a remote host.** Today `Sandbox::remote()` (an SSH host) means both
  "mounts nothing" and "the image lives elsewhere". Split it: `mounts()` comes from the
  provisioner's `describe` `binds`, `remote()` stays the SSH host. A VM sandbox takes the
  SSH path's copy-in (the clone as a volume made from a bundle, read-only folders copied
  in as root when their fingerprint changes, branches as bundles), keeps this host's
  image (no save/load), and keeps everything else of a local sandbox.
- **Runtime per project:** `[sandboxes] runtime` stays the default; a project's record in
  `sandboxes/projects.json` gets `runtime`, set at `add` (`--runtime container|vm|microvm`;
  `container` is `[sandboxes] container_runtime`, default today's `runtime` value).
  `Runtime::for_sandbox` reads it. Changing it on an existing project is refused for now:
  remove and add again.
- **Config:**

  ```toml
  [sandboxes]
  runtime = "podman"        # new projects: docker | podman | vm | microvm

  [vms]                     # both VM kinds, sandboxes and hosts
  # dir = "~/.local/share/vendetta/vms"
  # budget = "40G"          # allocated bytes in dir
  # min_free = "30G"        # on its filesystem
  # images = "podman"       # builds and pulls the images
  # cpus = 2
  # memory = "2g"
  # disk = "20G"            # each VM's OS disk, thin
  # libvirt = "qemu:///session"
  ```

  The provisioner gets `[vms]` as `settings` on every call. Per project: `--cpus`,
  `--memory`, `--disk` at `add` (`sandbox project set` changes them; applied at the next
  recreate).
- **People's sandboxes stay in Podman** (rule in `people.md`); VM runtimes are the admin's.

## Hosts (#61, #62)

### The host provisioner contract

Beside the sandbox contract in docs/plugins.md: `vendetta-provision-NAME host REQUEST`,
same framing (one JSON request, one answer, a deadline, nothing retried, nothing kept
between calls but the VMs themselves). The same two binaries serve it.

| Method | Params | Answer |
|---|---|---|
| `describe` | | `{kinds, kvm, max: {cpus, memory}, budget: {used, total, free}}` |
| `hosts` | | `{NAME: {status, cpus, memory, disk, disk_used, image, enrolled}}` |
| `create` | `spec`: `name`, `image`, `cpus`, `memory`, `disk`, `enroll: {url, code, worker_name, tags}` | `null`: the disks, the seed, started |
| `start`, `stop` | `name` | `null` |
| `update` | `name`, `image` | `null`: a new OS overlay on the new base; the home disk stays |
| `destroy` | `name` | `null`: the VM and every disk of it |
| `exec_command` | `name`, `user`, `command`, `terminal` | `{argv}`: a shell or the serial console, for `vendetta host shell` |

A host VM has two disks: `os.qcow2` (disposable, like a sandbox's container) and
`home.img` (sparse ext4: `/home` and `/var/lib/vendetta`, the worker's state, the Podman
store). The guest agent, vsock, the seed, and the budget are the sandbox ones.

### Core: `src/hosts/`

- **Records:** `hosts/made.json` on the worker that made each one (its parent): name,
  provisioner, sizes, the worker id once enrolled.
- **Enrollment hand-off:** the parent must be joined to a coordinator. `host create` asks
  the coordinator for an invite over its link: a new coordinator method
  `coordinator_invite_for {name}`, owner rights over a worker link only (today
  `coordinator_invite` is the coordinator's own socket only). The code goes into the seed
  (0600), never argv or logs; the core waits until `list_workers` shows the name `linked`
  (`VENDETTA_TEST_HOST_LINK_MS`, 3 min), then records the worker id. A timeout leaves the
  VM up and says how to see its console. The coordinator keeps one pending invite: create
  is one at a time per parent.
- **Provisioned workers are contained.** Enrollment marks the worker `provisioned_by:
  PARENT` on the coordinator, which then never seals a synced credential to it (the
  owner's approve refuses it, `provisioned_host`) and never grants it a lease job. Its
  Claude and git are the coordinator's proxies over its link (`[claude] login =
  "coordinator"` in its seeded config, no `claude` login inside), its tools the
  coordinator's gateway. Nothing of the owner's is copied in.
- **Destroy:** refused while any agent of that worker runs (`host_busy`, naming them),
  then `coordinator remove`, the provisioner's `destroy`, the record. Confirmation in the
  CLI (`--yes` to skip) and the apps.
- **Update:** Vendetta inside updates through the coordinator's release rollout like any
  worker ("Update every host"). `host update NAME` replaces the OS overlay (a new kernel
  or base), keeping `home.img`; `update-all` does it for stopped hosts only.

### CLI

`vendetta host` (Host = a computer, per the rename):

| Command | Does |
|---|---|
| `host create NAME [--kind vm\|microvm] [--cpus N] [--memory 4g] [--disk 40G] [--tag T]` | Make, boot, enroll; prints each step |
| `host list [--json]` | Hosts made here (kind, state, sizes, disk used, linked) and the `[hosts]` SSH hosts, marked |
| `host start\|stop NAME` | |
| `host update NAME` | New OS overlay, home kept |
| `host shell NAME` | A root shell through the guest agent |
| `host destroy NAME [--yes]` | Refused while agents run |

Control methods `host_list`, `host_create` (a job with steps, as `sandbox project add`),
`host_start`, `host_stop`, `host_update`, `host_destroy`, `host_options` (kinds the parent
can make, defaults, budget). Fleet routing sends each to the parent named by `at`.

### Sandboxes inside a host VM

- **VM host (#61):** yes. The `host` image has rootless Podman; container sandboxes run
  inside as on any host (that is #61's "runs an agent and a sandbox"). Their image is
  pulled inside, on `home.img`: about 1.2 GiB allocated per host, counted in the budget.
- **Micro VM host (#62):** agents only (recommended). Its point is a light worker that
  starts in seconds; container sandboxes inside would need the same 1.2 GiB image per host
  and the Podman store on its disk, and the VM boundary already isolates the whole
  worker. Same `host` image, with sandboxes refused by its seeded config
  (`[sandboxes] runtime = "none"`); turning them on later is a config switch, no new code.
- No VM inside a VM: nested KVM works here, but the budget and memory make it a poor default.

## Apps

- **New sandbox project:** a Runtime choice, Container / VM / Micro VM, each shown only
  where `sandbox_runtimes` (new: from each provisioner's `describe`) says it runs; one that
  cannot says why (no KVM, VMM missing). VM kinds add CPUs, memory, and disk with the
  `[vms]` defaults.
- **New host:** from the fleet list. Which worker makes it (only those whose
  `host_options` list a kind), VM or Micro VM, a size, tags. Then the job's steps (image,
  disks, boot, enroll, linked) and the host appears in the fleet.
- **A made host's page:** state, sizes, disk used, Start / Stop / Update / Destroy;
  Destroy confirms and lists running agents when refused.
- iOS is the reference; web and the chooser follow. The chooser gets `vendetta host` parity
  in its fleet view only if the owner asks.

## Decisions to make

1. **#62 sandboxes inside a micro VM host:** recommended agents only; container
   sandboxes later by config.
2. **Suspend and snapshots:** recommended none in v1. A recreate replaces the disposable
   OS overlay and keeps the volumes, so a "snapshot before recreate" protects nothing the
   container path does not. A memory snapshot is RAM-sized on disk (2 GiB per sandbox)
   against the disk budget, and the boot is 2-3 s. Later: pause (`ch-remote pause`, in
   RAM) for idle micro VMs.
3. **Claude for host VMs:** the coordinator's proxies (exists today). Alternative, the
   parent worker's proxies served into the host over vsock, is a new path; recommended
   only if the coordinator runs no Claude proxy.
4. **GPU passthrough (#59):** out of v1: it needs `qemu:///system`, VFIO binding, and root.
   `[vms] libvirt` can name the system URI later.
5. **Cloud VMs (#59, #61):** a later provisioner on the same host contract, one provider at
   a time.
6. **Image publishing:** CI publishes `-guest` and `-host` beside the sandbox image
   (+2 × ~1.3 GiB in the registry), or installs build them locally from the pulled sandbox
   image (adds about a minute and a Debian mirror at install). Recommended: CI.

## Tracks

Contract first: track 0 lands before the others start; then A-D in parallel, E after D's
methods merge.

| Track | Owns | Delivers |
|---|---|---|
| 0. Contract (one builder, short) | `crates/provision` (host contract types, `describe` `binds`/`kvm`), `crates/vm` public API stubs, docs/plugins.md both contracts | Wire types and doc; everything below compiles against them |
| A. VM library + guest | `crates/vm`, `vendetta-guest`, `integrations/sandbox/Dockerfile` `guest`/`host` targets and their units, `.forgejo/workflows/sandbox-image.yml` | Pipeline, budget, volumes, seed, vsock client and agent; unit tests on a small tar fixture (owners kept, budget refusal, seed contents, agent token and exit codes over a socket pair) |
| B. `plugins/provision-vm` | that plugin, `tests/sandbox_vm.py`, `tests/host_vm.py` | libvirt session, both contracts |
| C. `plugins/provision-microvm` | that plugin, `tests/sandbox_microvm.py`, `tests/host_microvm.py` | Cloud Hypervisor + passt under user units, both contracts |
| D. Core | `src/people/sandboxes/` (`mounts()`, per-project runtime), `src/hosts/`, `src/coordinator/enroll.rs` (`coordinator_invite_for`, `provisioned_by`), `crates/protocol` + docs/protocol.md, docs/sandboxes.md, new docs/hosts.md, config.example.toml, the skills if agent-facing wording changes | CLI, methods, routing, containment; unit tests with a stand-in provisioner |
| E. Apps | `ios/`, `web/`, `apps/tui` | New sandbox project runtime, New host, host page |

B and C both wait on A's API (not its implementation): they start against the stubs.
`tests/map.toml`: each track appends its own entries only.

## Tests

- **Unit (no KVM):** `crates/vm` as in track A; each provisioner against a stand-in VMM
  (`VENDETTA_TEST_VMM`: a script that records argv and answers like `virsh`/`ch-remote`);
  the core's host commands against a stand-in host provisioner and an owned coordinator.
- **Owned-host integration** (each `exclusive = "kvm"`: memory and timing): build the
  test's own image tag, run on owned workers and an owned coordinator, own XDG folders,
  own `[vms] dir` under the test's state folder, a 12 GiB budget.
  - `sandbox_vm.py`, `sandbox_microvm.py`: add → agent (stand-in harness) answers → attach
    pane shows its tmux → recreate keeps the clone and the Claude volume → a proxy socket
    answers through the link → remove `--purge`. The micro VM one asserts the agent's
    shell within `VENDETTA_TEST_MICROVM_START_MS` (default 10 s).
  - `host_vm.py`: create → `linked` on the coordinator → an agent runs there → a container
    sandbox there → destroy refused while it runs → destroy. `host_microvm.py`: the same
    without the sandbox, plus stop/start.
  - A budget case: a 2 GiB budget refuses `create` with `vm_disk_budget`.
  - Each skips with its reason: no `/dev/kvm` (or not writable), no `qemu-system-x86_64`/`virsh`
    or `cloud-hypervisor-static`, no `passt`, no libvirt session.
  - Teardown deletes every domain, unit, disk, base, and test image it made, then asserts
    its `[vms] dir` is empty and no `vendetta-microvm@` unit or session domain of its prefix is left.
- Disk per run: one base (~1.2 GiB) plus overlays and volumes, removed at the end.

## Order

1. Track 0, merged.
2. A, B, C, D in parallel (B and C on A's stubs; B first finishes `sandbox_vm.py`).
3. D's methods merged → E.
4. Integration tests per track, then one `run.py --changed main --run` on the batch.
5. Docs: docs/sandboxes.md (runtimes), docs/hosts.md, docs/plugins.md, the website's
   sandbox page, config.example.toml.
