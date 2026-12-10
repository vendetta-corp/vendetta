# VMs and micro VMs: sandboxes and hosts

Forgejo #59 (a sandbox in a full VM), #60 (a sandbox in a micro VM), #61 (a host as a
VM), #62 (a host as a micro VM). Builds on the provisioner contract (docs/plugins.md,
"Writing a provisioner"), SSH hosts' no-bind path (`crates/people/src/people/sandboxes/ssh_hosts.rs`),
the coordinator's enrollment and proxies (docs/coordinator.md), and leaves #41's
Kubernetes provisioner to its own issue. #57 (`machine-provision`) is not on main yet;
it runs through the link and needs nothing VM-specific.

Status: decided 2026-12-04 (decisions at the end); track 0 (contract, stubs, wire shapes)
merged; tracks A-D next.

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
  "mounts nothing" and "the image lives elsewhere". Split it: `mounts()` is false when the
  provisioner's `describe` says `no_binds`, `remote()` stays the SSH host. A VM sandbox takes the
  SSH path's copy-in (the clone as a volume made from a bundle, read-only folders copied
  in as root when their fingerprint changes, branches as bundles), keeps this host's
  image (no save/load), and keeps everything else of a local sandbox.
- **Runtime per project:** a project's record in `sandboxes/projects.json` gets
  `runtime`, a provisioner name (`docker`, `podman`, `vm`, `microvm`), set at `add`
  (`--runtime NAME`, `sandbox_project_create` `runtime`); `[sandboxes] runtime` is the
  default for new projects, and a record without one takes it, as today. The apps' Container
  is the container runtime `sandbox_runtimes` lists first. `Runtime::for_sandbox` reads it.
  Changing it on an existing project is refused for now: remove and add again (#82).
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
  # cloud_hypervisor = "/opt/ch/cloud-hypervisor"  # micro VMs' programs when not on PATH
  # ch_remote = "/opt/ch/ch-remote"
  # passt = "/usr/bin/passt"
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
| `describe` | | `{kinds, support: {available, reason?}, max_cpus, max_memory, budget: {used, total, free}}` |
| `hosts` | | `{NAME: {status, cpus, memory, disk, disk_used, image, enrolled}}` |
| `create` | `spec`: `name`, `image`, `cpus`, `memory`, `disk`, `config`, `enroll: {url, code, worker_name, tags}` | `null`: the disks, the seed, started |
| `start`, `stop` | `name` | `null` |
| `update` | `name`, `image` | `null`: a new OS overlay on the new base; the home disk stays |
| `destroy` | `name` | `null`: the VM and every disk of it |
| `exec_command` | `name`, `user`, `command`, `terminal` | `{argv}`: a shell or the serial console, for `vendetta host shell` |
| `build_command` | `tag`, `context`, `args` | `{argv}`: the `host` stage's build; the image's other calls are the sandbox contract's |

A host VM has two disks: `os.qcow2` (disposable, like a sandbox's container) and
`home.img` (sparse ext4: `/home` and `/var/lib/vendetta`, the worker's state, the Podman
store). The guest agent, vsock, the seed, and the budget are the sandbox ones.

### Core: `crates/people/src/hosts/`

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
- **Micro VM host (#62):** agents only (decided). Its point is a light worker that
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

## Decisions (owner, 2026-12-04)

1. **#62:** a micro VM host runs agents only; container sandboxes inside come later by
   config (`[sandboxes] runtime` in its seeded config), no new code (#81).
2. **No suspend or snapshots in v1.** A recreate replaces the disposable OS overlay and
   keeps the volumes, so a snapshot before recreate protects nothing the container path
   does not; a memory snapshot is RAM-sized on disk against the budget, and the boot is
   2-3 s. Pausing idle micro VMs (`ch-remote pause`, in RAM) may come later (#80).
3. **Host VMs take Claude and git from the coordinator's proxies** over their link, as any
   joined worker. No parent-worker proxy path.
4. **No GPU passthrough in v1** (`qemu:///system`, VFIO, root). `[vms] libvirt` can name
   the system URI later (#79).
5. **Cloud VMs later**, a provisioner on the same host contract, one provider at a time (#41).
6. **CI publishes the `-guest` and `-host` images** beside the sandbox image, labelled
   with the same commit and sources hash; installs pull them as they pull the sandbox one.

## Tracks

Track 0 is merged: the wire types and stubs every track codes against. A, B, C, and D
run in parallel; E starts once D's methods are merged. Each track keeps to its files;
`tests/map.toml` is append-only per track, and `Cargo.lock` is regenerated on rebase.
A public signature of a track 0 stub changes only through the manager, who tells the
tracks that call it.

### 0. Contract (merged)

- `crates/provision`: `Description` `no_binds` and `vm` (`VmSupport`); `host.rs`
  (`HostRequest`, `HostCall`, `HostSpec`, `Enroll` (its code never in `Debug`),
  `HostInfo`, `HostDescription`, `Budget`, `NOT_SUPPORTED`); `Provisioner::host` (default
  refuses); `run` takes `host REQUEST`; `Driver::host`. Added after B: the host
  contract's `build_command` (`HostRequest::BuildCommand`, the `host` stage), served by
  both VM provisioners.
- `crates/vm`: `settings` (`VmSettings` from `[vms]`, `bytes`), `layout`, `support::probe`,
  `guest` (`PORT`, `Dial`, `Hello`, `Tty`, `Frame` and its framing, tested), `volume::serial`;
  stubs answering "not built yet": `budget`, `image`, `disk`, `volume`, `seed`, `guest::exec`.
- `plugins/provision-{vm,microvm}`: crates with `Libvirt` and `CloudHypervisor` refusing
  every call; in the workspace's default members and `integrations/binaries.txt`.
- `crates/protocol/src/rpc/hosts.rs`: `sandbox_runtimes`, `host_options`, `host_list`,
  `host_create`, `host_start`, `host_stop`, `host_update`, `host_destroy`,
  `coordinator_invite_for`, and the refusals `host_busy`, `provisioned_host`,
  `host_needs_coordinator`. Not in any `schemas()` yet: the schema test refuses a listed
  method the worker does not serve.
- docs/plugins.md: `describe`'s new fields and "Writing a host provisioner".

### A. VM library and guest

- **Owns:** `crates/vm/**`; `integrations/sandbox/Dockerfile` (new `guest` and `host`
  stages after the sandbox stage, which stays as it is); `integrations/sandbox/guest/**`
  (units, the seed generator, modules-load); `.github/workflows/sandbox-image.yml`;
  `tests/vms_image.py`.
- **Builds:** the stubs; `vendetta-guest` (a bin in `crates/vm`, built into the guest image,
  not installed on hosts); the guest's boot contract below; CI publishing `-guest` and
  `-host`.
- **Guest boot contract** (B and C code against it): direct kernel boot, cmdline `root=/dev/vda
  rw console=ttyS0 quiet`; the OS disk is the first virtio disk, the seed has serial
  `seed`, each volume `volume::serial(name)`; `vendetta-guest` listens on vsock `PORT` as
  soon as `multi-user` starts; `exec` of `systemctl poweroff` as root shuts down; a sandbox
  guest starts `vendetta-sandbox.service` (the entrypoint, the seed's env, workdir, and
  `TasksMax`), a host guest `vendetta-enroll.service` (once) then the worker and scheduler.
- **Tests:** unit tests on a small tar fixture (owners and modes kept in the ext4, read with
  `debugfs`; a base made once per image id; prune keeps backed bases; the budget refuses
  with `vm_disk_budget` naming the figures; seed contents; the agent refusing a wrong token,
  exit codes, signals as 128 + n, a pty's resize, over a Unix socket pair).
  `tests/vms_image.py` (`exclusive = "kvm"`): the test sandbox image's `guest` target into
  a base, booted with bare `qemu-system-x86_64` and with `cloud-hypervisor-static`, `id`
  through the agent in each, everything deleted after; skipped with its reason.
- **Delivered** (what B, C, and D use):
  - Images: `--target guest` and `--target host`; a build with no target is still the
    sandbox (its stage is now named `sandbox`, and the last stage is `FROM sandbox`). A
    `BINARIES=context` build of `guest` needs `vendetta-guest` in the context, `host` also
    `vendetta-provision-podman` (D's `context_files`). CI publishes
    `vendetta-sandbox-guest:latest` and `vendetta-sandbox-host:latest` beside
    `vendetta-sandbox:latest` (one GitHub Actions job each).
  - The guest keeps no image config: `vendetta-guest install` saves the image's `ENV` to
    `/etc/vendetta-guest/image.json`, which the sandbox unit and every `exec` start from,
    then the seed's `env`, then the hello's. A host's is only `PATH` and `LANG`.
  - Volumes mount at their seed path with `nodev,nosuid`; an empty one first gets what the
    image has there, as a container runtime fills a new named volume. The root filesystem
    grows to the OS disk's size at boot (`resize2fs`). A host's home disk is a volume at
    `/home`; `/var/lib/vendetta` links to `/home/.vendetta`, so the enrollment mark and
    the worker's home survive `update`. The seed's `config` becomes
    `~agent/.config/vendetta/config.toml` once, when missing.
  - `guest::wait_ready(dial, token, timeout)` waits for a boot; `guest::connect` and
    `guest::session` are the parts of `exec`. `disk::{names, backing, OS, HOME, SEED}`,
    `image::{bases, Images::from_settings}`, `vendetta_vm::allocated`.
  - Booted by `tests/vms_image.py`: QEMU about 7-13 s to the agent's answer, Cloud
    Hypervisor 2-4 s. Cloud Hypervisor reads the qcow2 OS disk over the raw base
    (`backing_files=on`): the base stays raw. Cloud Hypervisor v54 refuses a disk without
    `image_type`: the seed and volumes are `image_type=raw`.
  - `crates/vm/examples/vm-tool.rs` drives the library by hand (bases, disks, volumes,
    seeds, `exec`, `wait`, `prune`).
  - Local builds: an install carries `vendetta-guest`, and `image build --local` puts it in
    a VM image's context, a host's with `vendetta-provision-podman` (#112, done). The
    enrollment code reaches `coordinator join URL -` on its stdin (#113, with track D).

### B. `plugins/provision-vm` (libvirt session)

- **Owns:** `plugins/provision-vm/**`, `tests/vms_provision_vm.py`.
- **Codes against:** `vendetta_provision::{Provisioner, Call, Request, Spec, Description,
  VmSupport, host::*}`; `vendetta_vm::{settings, layout, budget, image, disk, volume, seed,
  guest, support}`; the guest boot contract (A).
- **Builds:** both contracts per "Sandboxes in VMs" and "Hosts": domains in
  `[vms] libvirt` (`qemu:///session`), passt user networking, vhost-vsock with
  `<cid auto='yes'/>` (the CID read back from `virsh dumpxml`), memory balloon with free
  page reporting, `on_crash=restart` and autostart, `setup`'s `vendetta-vms.service`;
  `main` answers `exec NAME [--user U] [--workdir W] [--env K=V]… [--tty] -- ARGV` through
  `guest::exec` with `Dial::Kernel`, before `vendetta_provision::run`. Until A's stages
  land, a guest image can be made as the spike did (the sandbox image plus
  `linux-image-cloud-amd64 systemd-sysv udev`).
- **Tests:** unit tests against a stand-in `virsh` (`VENDETTA_TEST_VMM`: records argv,
  answers from fixtures): domain XML (disk order and serials, vsock, passt, no host
  paths beyond the VM's folder), states, refusals (`save_command`, `load_command`
  `not_supported`). `tests/vms_provision_vm.py` (`exclusive = "kvm"`): the contract by
  `vendetta-provision-vm call|host` alone: `create` → `exec` → `containers` and `stats` →
  `stop`/`start` → `remove`, and `host create` with a stand-in enrollment → `hosts` →
  `destroy`; a 2 GiB budget refused; teardown asserts no domain of its prefix and an empty
  `[vms] dir`.
- **Delivered** (what D uses):
  - Each VM's record is `disks/NAME/vm.json` (0600: role, sizes, image id, the agent's
    token, the seed without its enrollment), its domain `disks/NAME/domain.xml`, its serial
    console `disks/NAME/console.log`. The domain carries `<vendetta:vm role=…/>` metadata
    and a pvpanic device, so a guest's panic restarts it (`on_crash`); a guest's own poweroff
    leaves it off. `start` marks it autostart, `stop` unmarks it; `setup` writes and enables
    `vendetta-vms.service` (connects to the session at login, whose daemon starts the marked
    ones; with linger, after a reboot).
  - `exec_command`'s argv is `vendetta-provision-vm exec NAME --dir DIR --connect URI
    [--user U] [--workdir W] [--tty] [--env K=V]… -- ARGV`; the CID is read from the live
    domain on each exec. A sandbox's default user is `agent`, a host's `root`; an empty
    command is `bash -l`.
  - `create` and `start` return once the guest agent runs `true`. `stop` powers off
    through the agent, 20 s, then `virsh destroy`. `build_command` adds `--target guest`,
    the host contract's `--target host`.
    `run_once` without volumes is the image runtime's container; with volumes it runs in
    the running VM that has them at the same paths, else in a transient VM (synced, then
    removed), since an ext4 volume is never attached to two VMs. `save_command` and
    `load_command` are refused `not_supported`; `image_remove` is refused while a VM uses
    the image, then prunes the bases.
  - A host's home disk is serial `home`, mounted at `/home` through the seed. Once `hosts`,
    `stop`, or `update` sees `/var/lib/vendetta/enrolled`, the seed is rewritten without
    the enrollment.

### C. `plugins/provision-microvm` (Cloud Hypervisor)

- **Owns:** `plugins/provision-microvm/**`, `tests/vms_provision_microvm.py`.
- **Codes against:** as B.
- **Builds:** both contracts with `cloud-hypervisor-static` and `ch-remote-static`
  (`[vms]` may name paths), each VM `vendetta-microvm@NAME.service` (a user unit the
  plugin writes; `Restart=on-failure`; enabled while started) with its `passt
  --vhost-user` beside it in the unit, hybrid vsock at a 0600 socket in the VM's runtime
  folder, qcow2 OS disk with `backing_files=on` (check a raw backing file first; keep a
  qcow2 base if it fails and tell A), balloon with free page reporting, landlock and seccomp
  on; `exec` as B with `Dial::Hybrid`.
- **Tests:** unit tests against stand-in `ch-remote` and `systemctl` (unit text, argv, states).
  `tests/vms_provision_microvm.py` (`exclusive = "kvm"`): as B's, plus `create` to a
  shell answering within `VENDETTA_TEST_MICROVM_START_MS` (10 s); teardown asserts no
  `vendetta-microvm@` unit of its prefix and an empty `[vms] dir`.

- **Delivered** (what D uses):
  - A raw ext4 base works as the qcow2 overlay's backing file under Cloud Hypervisor
    v54 with landlock on (one `--landlock-rules path=BASE,access=r` for it); bases stay raw.
  - Each VM's record is `disks/NAME/microvm.json` (0600: the agent's token, sizes, the
    base's files, the runtime folder). The unit `vendetta-microvm@NAME.service`, written
    where the user manager reads its user's units (its `UnitPath` entry under the home
    folder, whatever the caller's `XDG_CONFIG_HOME`), runs `vendetta-provision-microvm
    boot --dir DIR NAME`: passt in the foreground, then the VMM once passt's socket is up;
    it exits with the VMM, so the unit restarts on a crash and not on a poweroff. Enabled
    while started (`WantedBy=default.target`): with linger, VMs come back after a reboot
    and `setup` has nothing to install. Sockets in `$XDG_RUNTIME_DIR/vendetta-microvm/NAME`
    (0700): `vsock.sock`, `passt.sock`, `api.sock`. The serial console is the unit's journal.
  - `exec_command`'s argv is `vendetta-provision-microvm exec --dir DIR NAME [--user U]
    [--workdir W] [--tty] [--env K=V]… -- ARGV` (`--dir` added: the record holds the
    token and the socket). A sandbox's default user is `agent` (the guest stage's
    config names `root`); a host's `root`; an empty command is `bash -l`.
  - `create` and `start` return once the guest agent runs `true`. `stop` powers off
    through the agent (ACPI's power button when the agent is down), 20 s, then stops
    the unit. `build_command` adds `--target guest`, the host contract's `--target
    host`. `save_command` and `load_command` are refused `not_supported`; `volume_remove`
    and `image_remove` are refused while a VM's record names the volume or image (#176);
    `image_remove` then prunes the bases (#177).
    `run_once` with volumes runs as B's does (decided after B): in the running sandbox holding them at the
    same paths, else a throwaway VM (`vendetta-once-PID`, 1 GiB, a NIC only with `network`),
    synced and removed after; one holding them elsewhere, or only some, refuses. So the
    core reads a stopped VM sandbox's branches as a container's (`ssh_hosts::heads`), with
    no VM case (#115).
  - A host's seed is rewritten without its enrollment once `hosts` sees
    `/var/lib/vendetta/enrolled`; the record never holds the code.
  - `[vms] cloud_hypervisor`, `ch_remote`, and `passt` name the programs when they are
    not on `PATH` (#111); a VM's record keeps what its last start used, which `boot` runs.

### D. Core

- **Owns:** `crates/people/src/people/sandboxes/**` (`mounts()`, the per-project `runtime`, `[vms]` as
  settings, `sandbox_runtimes`); `crates/people/src/hosts/**` (new: `made.json`, the jobs, `vendetta
  host`, `vendetta vm prune`); the method tables and server arms in `src/control/**`;
  `crates/protocol/src/rpc/{hosts,people}.rs` (registering each method in `schemas()` as
  it is served; `sandbox_project_create` gets `runtime` and `size: VmSize`);
  `crates/coordinator/src/coordinator/**` (`coordinator_invite_for` over a worker link, `provisioned_by` in the
  registry, the credential seal and leases refusing a provisioned worker); `crates/base/src/config.rs`
  (`[vms]`); `docs/protocol.md`, `docs/schema/`, `docs/sandboxes.md`, new `docs/hosts.md`,
  `docs/coordinator.md`, `config.example.toml`, `docs/dev/{sandboxes,people}.md`, new
  `docs/dev/hosts.md` with its root `AGENTS.md` row; `tests/vms_sandbox.py`,
  `tests/vms_host.py`.
- **Codes against:** `vendetta_provision::Driver::{call, host}` and `host::*`; the
  protocol shapes in `rpc/hosts.rs`; `vendetta_vm::{settings, image::prune}`.
  A host's image built here is the host contract's `build_command` (the `host` stage);
  checking, tagging, pulling (`vendetta-sandbox-host`), and removing it are the same
  provisioner's sandbox calls.
- **Tests:** unit tests with a stand-in provisioner (a script answering both contracts): a
  `no_binds` sandbox gets no binds and takes the copy-in path while keeping this host's
  image; a project's `runtime` picks its provisioner; `host create` refused without a
  coordinator, the code only in the `create` call (never a log or the job's steps), destroy
  refused `host_busy` naming the agents; on an owned coordinator, `coordinator_invite_for`
  owner-only over a link, a provisioned worker refused a credential approval and a lease.
  End to end, once B and C merge (`exclusive = "kvm"`, `--kind vm|microvm`):
  `tests/vms_sandbox.py` (add → a stand-in agent answers → attach pane → recreate keeps the
  clone and the Claude volume → a proxy socket answers through the link → remove `--purge`)
  and `tests/vms_host.py` (create → linked on an owned coordinator → an agent runs there →
  for `vm`, a container sandbox there → destroy refused while it runs → destroy).

- **Delivered** (what E uses):
  - Methods `sandbox_runtimes`, `host_options`, `host_list`, `host_create|start|stop|update|destroy`
    (each a job of the same kind, its target the host's name), `sandbox_project_create`'s
    `runtime` and `size`, `runtime` on `sandbox_projects` and `list_sandboxes` rows; all in
    docs/protocol.md and the schema. `sandbox project set --memory/--cpus/--disk` (CLI only).
  - The host provisioner's request goes on stdin (`host -`), so the code is in no argv;
    `coordinator join URL -` reads the code from stdin (#113: the guest's enroll pipes it).
  - The coordinator's link calls `coordinator_invite_for`, `coordinator_provisioned`,
    `coordinator_remove_provisioned`; a made host's worker is sealed nothing, refused
    `provisioned_host` for approvals and invites, and `lease_acquire` answers it the holder.
  - Images per target (`sandboxes/image.json`, `image-guest.json`, `hosts/image.json`):
    the guest built by the VM runtime's `build_command`, the host by the host kind's
    provisioner's host `build_command`.
  - Host methods and `jobs` take `at`, a worker's name, routed by the coordinator's
    `fleet_host` (#114).
  - A stopped VM sandbox's unfetched branches are read in a throwaway run on its clone
    volume, as an SSH host's (#115).
  - End to end (#116), each `--kind vm|microvm`: `tests/vms_sandbox.py` and
    `tests/vms_host.py`, from a local install (the guest and host images built here). They
    found and fixed: `/run/vendetta-link` made at a guest's boot (`/run` is a tmpfs there);
    the link's reporter in a VM is the guest agent's child (`report::is_reporter`); a VM
    clone volume's empty `lost+found`; a host's worker had no tmux terminal and no Claude
    Mod; a loopback `[coordinator] url` given to a host as its gateway, which passt maps to
    loopback; `host create`'s steps shorter than a poll. `create_agent` right after a sandbox or host
    links waits for its terminal (#137). On a `vm` host, a container sandbox, its image
    copied in from the parent with `podman save` and `load` (#145).

### E. Apps (after D's methods merge)

- **Owns:** `ios/`, `web/`, `apps/tui`, `plugins/app` if a frame is needed.
- New sandbox project's runtime choice from `sandbox_runtimes`; New host from
  `host_options`; the host page from `host_list` and the `host_*` jobs. iOS first.
- **iOS delivered:** `Views/HostsViews.swift` (Settings → Fleet → Hosts, New Host, a host's
  page, New Project's Runtime), `Model/HostsModel.swift` (each fleet worker read with and
  without `at`, deduped by the answer's `worker`; another worker's jobs polled with
  `jobs list {at}` while one runs), VendettaKit `Hosts.swift` and `HostsTests`; the mock
  `MockHosts.swift` (`MUX_HOSTS=1|nokvm|busy`), driven by `ios/scripts/isim-hosts.sh`.

## Tests

Every VM test: owned workers and coordinator, its own XDG folders and `[vms] dir` with a
12 GiB budget, its own image tags; `exclusive = "kvm"`; skipped with the reason (no
writable `/dev/kvm`, no `qemu-system-x86_64` or `virsh`, no `cloud-hypervisor-static`, no
`passt`, no libvirt session); teardown deletes every domain, unit, disk, base, and image it
made and asserts its `[vms] dir` is empty. One base (~1.2 GiB) plus overlays per run.
Names avoid `tests/sandboxes_vm.py`, which is the SSH host test on a VM.

## Order

1. Track 0, merged.
2. A, B, C, D in parallel. A lands the `guest` stage first: B and C boot it.
3. B and C merged → D's end-to-end tests. D's methods merged → E.
4. One `run.py --changed main --run` on the batch.
5. Docs: docs/sandboxes.md (runtimes), docs/hosts.md, the website's sandbox page,
   config.example.toml (D).
6. disk-guard learns the VM folder and `vendetta vm prune` (#83).
