# Hosts

Hosts a worker makes as VMs (`hosts`, docs/hosts.md). Read with `sandboxes.md` and `coordinator.md`; design: `plans/vms.md`.

## Rules

- The enrollment code goes from the coordinator's answer into `HostSpec.enroll` and the provisioner's stdin only: never an argv, log, error, job step, or `made.json`.
- Both VM provisioners keep their VMs in the one `[vms] dir`. A VM is made aside (`vendetta_vm::making`) and renamed into `disks/` when whole; only the provisioner whose record it holds removes it. One with its record and no domain or unit is off, never unfinished: it may hold a host's home.
- A create's record is written before the provisioner runs and removed when it fails with no VM left.
- A create needs this worker joined and linked; one at a time (the coordinator keeps one pending invite). A link timeout (`VENDETTA_TEST_HOST_LINK_MS`) leaves the VM up.
- A call with `at` is checked as the owner's here, then forwarded through the coordinator, which passes on `route::HOST_CALLS` only.
- A provisioned worker is contained: left out of `seal_keys`, refused by `credential_put` for holder keys and by `coordinator_invite_for`, skipped when choosing the Master or relaying coordinator plugins; `lease_acquire` answers it the holder, so its plugins read standby; it has no part in the app's devices (`coordinator-apps.md`, Devices). Only its parent invites, lists, and removes it.
- Destroy is refused while any agent of its worker runs (`host_busy`).
- Seeded config: `[plugins.terminal-tmux]`, `[claude] login = "coordinator"`, its tags, and `[sandboxes] runtime` `podman` on a `vm`, `none` on a `microvm`.
- passt args: `vendetta_vm::net` only; `--no-map-gw` unless `host_loopback` (worked out from `[coordinator] url` on create and start). Full VMs run their own passt unit (libvirt's can't drop the mapping).

## Tests

`tests/vms_host.py --kind vm|microvm` (`exclusive = "kvm"`) copies the parent's local sandbox image in by `podman save`/`load` (it matches no registry), holds libvirt's session open from the real folders so the worker starts none in the test's, and fails on any process left with the test's folders.
