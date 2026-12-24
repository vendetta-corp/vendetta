# Hosts

Hosts a worker makes, as VMs or runs (`hosts`, docs/hosts.md). Read with `sandboxes.md` and `coordinator.md`; design: `plans/vms.md`.

## Rules

- The enrollment code goes from the coordinator's answer into `HostSpec.enroll` and the provisioner's stdin only: never an argv, log, error, job step, or `made.json`.
- A create's record is written before the provisioner runs and removed when it fails with no VM left.
- A create needs this worker joined and linked; one at a time (the coordinator keeps one pending invite). A link timeout (`VENDETTA_TEST_HOST_LINK_MS`) leaves the VM up.
- A call with `at` is checked as the owner's here, then forwarded through the coordinator, which passes on `route::HOST_CALLS` only.
- A provisioned worker is contained: left out of `seal_keys`, refused by `credential_put` for holder keys and by `coordinator_invite_for`, skipped when choosing the Master or relaying coordinator plugins; `lease_acquire` answers it the holder, so its plugins read standby; it has no part in the app's devices (`coordinator-apps.md`, Devices). Only its parent invites, lists, and removes it.
- A run (`hosts/runs.rs`) is a host of a kind an installed provisioner's `describe` marks with `run`: nothing outside a plugin names one. Its kind goes with the invite, so the coordinator knows a run's worker (`Record::run`): no git proxy, no part in a rollout, never a project's file or a declared agent, and not remembered once it left.
- A listing never waits on a provisioner's `check`: it shows the last answer, asks behind it, and publishes `projects` when that changed. A launch asks it first.
- A run is made by a launch's owner or manager only, never a schedule's: its answer has a `job` and no `clone`. One that fails leaves no record and no worker.
- The runs' sweep (`runs::tidy`, each minute while linked) acts on the coordinator's answer alone: a worker gone from it is forgotten, one unlinked for 10 minutes (`VENDETTA_TEST_RUN_GONE_MS`) is removed. Never a VM.
- Destroy is refused while any agent of its worker runs (`host_busy`).
- Seeded config: `[plugins.terminal-tmux]`, `[claude] login = "coordinator"`, its tags, and `[sandboxes] runtime` `podman` on a `vm`, `none` on a `microvm`.
- passt args: `vendetta_vm::net` only; `--no-map-gw`, and `--map-host-loopback` only with `host_loopback` (from `[coordinator] url`). Full VMs run their own passt unit (libvirt's can't drop the mapping).

## Tests

`tests/vms_host.py --kind vm|microvm` (`exclusive = "kvm"`) copies the parent's local sandbox image in by `podman save`/`load` (it matches no registry), holds libvirt's session open from the real folders so the worker starts none in the test's, and fails on any process left with the test's folders.
